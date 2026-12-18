//! The open folder's workspace index (P-06, ADR 0351): project and `deps/` symbols built by
//! `ide_index::index_workspace_cached` on a worker thread, from one app-wide
//! [`DepCache`] with the project entry on (ADRs 0260, 0303).
//!
//! - **Off the startup path.** The workspace starts the first build after `ttw.s1` (the
//!   tree and the restored file are drawn), never before; the build runs on its own thread
//!   with at most [`index_threads`] scanner threads, so the UI thread keeps a core.
//! - **One pointer swap.** Each build is published as an `Arc<`[`Published`]`>`: the
//!   table, the symbol picker's rows and candidates (built on the worker too), and what the
//!   caches did. The UI replaces the [`Handle`]'s pointer; readers (Ctrl+T, go to
//!   definition) take the `Arc` and never wait for a build.
//! - **Rebuilds.** A `mix.lock` change, a finished `mix deps.*` job (other than
//!   `deps.compile`) for the folder, and changed Elixir sources ask for a rebuild. Requests
//!   that arrive while a build runs coalesce into one more build. With the caches warm a
//!   rebuild reads only the changed files (project entry) and the changed dependencies.
//! - **Syntactic answers.** [`resolve`] finds a module (`Foo.Bar`, an `alias`ed or nested
//!   name, `__MODULE__`) or `Module.fun` in the table: the go-to-definition fallback when
//!   Expert is not ready or finds nothing, labelled syntactic (ADR 0352).

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui_kit::SharedString;
use ide_index::{
    Candidate, CandidateKind, DepCache, DepCacheStats, FileId, IndexOptions, SymbolTable,
    index_workspace_cached,
};

use crate::picker::{Payload, PickerItem};

/// The URI fragment a syntactic definition link carries, so the jump can say so.
pub const SYNTACTIC_FRAGMENT: &str = "#syntactic";

/// The workspace's current index, shared with the editors (UI thread only). Publishing a
/// build replaces the pointer; `None` before the first build of a folder.
pub type Handle = Rc<RefCell<Option<Arc<Published>>>>;

/// The current index of `h`, if one was published.
pub fn current(h: &Handle) -> Option<Arc<Published>> {
    h.borrow().clone()
}

/// The app's one dependency cache (ADR 0260), with the project entry on (ADR 0303): the
/// user cache directory, or `<IRIDIS_DATA_DIR>/cache/index` when that override isolates a
/// profile (perf runs keep their cold and warm states to themselves).
pub fn cache() -> &'static DepCache {
    static CACHE: OnceLock<DepCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        let dir = if std::env::var_os(crate::paths::ENV_DATA_DIR).is_some_and(|v| !v.is_empty()) {
            crate::paths::cache_dir().map(|d| d.join("index"))
        } else {
            DepCache::default_dir()
        };
        DepCache::new(dir).with_project_cache(true)
    })
}

/// Scanner threads for one build: half the machine, at most 4. On phoenix-with-deps a warm
/// build takes ~8 ms on 4 threads and ~7 ms on 16 (docs/perf/p-03-p-04.md), so more
/// threads buy little and would take cores from the UI and the outline (ADR 0351).
pub fn index_threads() -> usize {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get());
    (n / 2).clamp(1, 4)
}

/// Why a build ran (logged; several requests may merge into one build).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reasons {
    /// The folder was opened.
    pub open: bool,
    /// `mix.lock` changed, or a `mix deps.*` job finished.
    pub deps: bool,
    /// Elixir sources changed (saved, or changed on disk).
    pub files: bool,
}

impl Reasons {
    fn merge(&mut self, o: Reasons) {
        self.open |= o.open;
        self.deps |= o.deps;
        self.files |= o.files;
    }

    fn label(self) -> &'static str {
        match (self.open, self.deps, self.files) {
            (true, _, _) => "open",
            (false, true, true) => "deps + files",
            (false, true, false) => "deps",
            _ => "files",
        }
    }
}

/// A finished build, as published to the UI.
pub struct Published {
    /// The folder.
    pub root: PathBuf,
    /// The table (finished: ready for lookups).
    pub table: SymbolTable,
    /// Module rows by file: `(file, row index)` sorted, for nested names and local calls.
    file_modules: Vec<(u32, u32)>,
    /// Ctrl+T rows (project symbols first, then `deps/`), candidate `i` = row `i`.
    pub items: Arc<[PickerItem]>,
    /// The rows' match candidates.
    pub cands: Arc<ide_search::Candidates>,
    /// 1 for the folder's first build.
    pub generation: u64,
    /// What the build did.
    pub report: Report,
}

/// What one build did (logged; shown in About).
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// Why it ran.
    pub reason: &'static str,
    /// `index_workspace_cached`, wall clock.
    pub index_ms: f64,
    /// Building the picker rows.
    pub items_ms: f64,
    /// Files indexed (project and deps).
    pub files: usize,
    /// Symbol rows.
    pub rows: usize,
    /// Scanner threads.
    pub threads: usize,
    /// The caches' hits and misses.
    pub cache: DepCacheStats,
}

impl Report {
    /// One line for the log and the About dialog.
    pub fn line(&self) -> String {
        let c = &self.cache;
        format!(
            "{} files, {} symbols in {:.1} ms ({} threads, {}); deps: {} locked + {} stat hits, \
             {} misses; project: {} hits, {} misses; {} files scanned",
            self.files,
            self.rows,
            self.index_ms,
            self.threads,
            self.reason,
            c.locked_hits,
            c.stat_hits,
            c.misses,
            c.project_hits,
            c.project_misses,
            c.scanned_files,
        )
    }
}

enum Cmd {
    Build(Reasons),
    Stop,
}

/// Build requests not finished yet (counted when sent, uncounted after the build that
/// served them wrote its cache entries).
#[derive(Default)]
struct Pending {
    n: Mutex<usize>,
    cv: Condvar,
}

/// The way into a worker's thread.
#[derive(Clone)]
struct Link {
    tx: Sender<Cmd>,
    pending: Arc<Pending>,
}

impl Link {
    fn build(&self, why: Reasons) {
        if let Ok(mut n) = self.pending.n.lock() {
            *n += 1;
        }
        if self.tx.send(Cmd::Build(why)).is_err() {
            self.pending.done(1);
        }
    }
}

impl Pending {
    fn done(&self, served: usize) {
        if let Ok(mut n) = self.n.lock() {
            *n = n.saturating_sub(served);
            self.cv.notify_all();
        }
    }
}

/// Builds one folder's index on its own thread (see the module docs). Dropping it stops
/// the thread after any build in progress (it is not joined: its cache writes finish on
/// their own).
pub struct Worker {
    link: Link,
    /// Finished builds (`Err`: the folder could not be indexed).
    pub results: async_channel::Receiver<Result<Arc<Published>, String>>,
    /// Alive while the worker is (the deps-job forwarder holds a `Weak`).
    _alive: Arc<()>,
}

impl Worker {
    /// Starts the thread for `root` with the app's [`cache`] (nothing is built until
    /// [`Worker::request`]).
    pub fn start(root: PathBuf) -> Option<Worker> {
        Self::start_with(root, cache().clone())
    }

    /// [`Worker::start`] with another cache (tests).
    pub fn start_with(root: PathBuf, cache: DepCache) -> Option<Worker> {
        let (tx, rx) = channel();
        let (res_tx, results) = async_channel::unbounded();
        let link = Link {
            tx,
            pending: Arc::default(),
        };
        let pending = link.pending.clone();
        let r = root.clone();
        std::thread::Builder::new()
            .name("iridis-index".into())
            .spawn(move || run(r, cache, rx, res_tx, pending))
            .ok()?;
        let alive = Arc::new(());
        jobs_register(&root, link.clone(), Arc::downgrade(&alive));
        Some(Worker {
            link,
            results,
            _alive: alive,
        })
    }

    /// Asks for a build (merged with any already waiting).
    pub fn request(&self, why: Reasons) {
        self.link.build(why);
    }

    /// Waits at most `timeout` until no build is running or waiting and the last build's
    /// cache entries are written (quit: the next session reads them). True when idle.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let p = &*self.link.pending;
        let Ok(g) = p.n.lock() else { return false };
        match p.cv.wait_timeout_while(g, timeout, |n| *n > 0) {
            Ok((g, _)) => *g == 0,
            Err(_) => false,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.link.tx.send(Cmd::Stop);
    }
}

/// How long a rebuild for changed files waits for more requests (saves and the watcher's
/// batch for the same write arrive close together).
const COALESCE: Duration = Duration::from_millis(40);

fn run(
    root: PathBuf,
    cache: DepCache,
    rx: Receiver<Cmd>,
    out: async_channel::Sender<Result<Arc<Published>, String>>,
    pending: Arc<Pending>,
) {
    let threads = index_threads();
    let opts = IndexOptions {
        threads,
        ..IndexOptions::default()
    };
    let mut generation = 0;
    'outer: while let Ok(cmd) = rx.recv() {
        let Cmd::Build(mut why) = cmd else { break };
        let mut served = 1;
        if !why.open {
            std::thread::sleep(COALESCE);
        }
        loop {
            match rx.try_recv() {
                Ok(Cmd::Build(w)) => {
                    why.merge(w);
                    served += 1;
                }
                Ok(Cmd::Stop) => break 'outer,
                Err(_) => break,
            }
        }
        let t0 = Instant::now();
        let built = index_workspace_cached(&root, &opts, &cache);
        let index_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let mut c = match built {
            Ok(c) => c,
            Err(e) => {
                let _ = out.send_blocking(Err(e.to_string()));
                pending.done(served);
                continue;
            }
        };
        generation += 1;
        let table = std::mem::take(&mut c.index.table);
        let t1 = Instant::now();
        let (items, cands) = symbol_items(&table, &root);
        let file_modules = file_modules(&table);
        let report = Report {
            reason: why.label(),
            index_ms,
            items_ms: t1.elapsed().as_secs_f64() * 1000.0,
            files: c.index.stats.files,
            rows: table.len(),
            threads: c.index.stats.threads,
            cache: c.cache.clone(),
        };
        let p = Published {
            root: root.clone(),
            table,
            file_modules,
            items,
            cands,
            generation,
            report,
        };
        if out.send_blocking(Ok(Arc::new(p))).is_err() {
            break;
        }
        // The scanned entries go to disk before the requests count as served (quit waits).
        c.wait_for_writes();
        pending.done(served);
    }
    pending.done(usize::MAX);
}

// ---- `mix deps.*` jobs ---------------------------------------------------------------------

type Registry = Mutex<Vec<(PathBuf, Link, std::sync::Weak<()>)>>;

/// Workers to tell when a deps job of their folder finishes.
fn jobs_registry() -> &'static Registry {
    static REG: OnceLock<Registry> = OnceLock::new();
    REG.get_or_init(|| {
        // One thread for the app: it forwards finished jobs to the registered workers.
        let rx = crate::services::job_queue().subscribe();
        let _ = std::thread::Builder::new()
            .name("iridis-index-jobs".into())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    let ide_mix::jobs::JobEvent::Finished(rec) = ev else {
                        continue;
                    };
                    if !changes_deps(&rec.kind) {
                        continue;
                    }
                    let Ok(mut reg) = jobs_registry().lock() else {
                        break;
                    };
                    reg.retain(|(_, _, alive)| alive.strong_count() > 0);
                    for (root, link, _) in reg.iter() {
                        if *root == rec.project {
                            link.build(Reasons {
                                deps: true,
                                ..Reasons::default()
                            });
                        }
                    }
                }
            });
        Mutex::new(Vec::new())
    })
}

fn jobs_register(root: &Path, link: Link, alive: std::sync::Weak<()>) {
    if let Ok(mut reg) = jobs_registry().lock() {
        reg.retain(|(_, _, a)| a.strong_count() > 0);
        reg.push((root.to_owned(), link, alive));
    }
}

/// `mix deps.get`, `deps.update`, `deps.unlock`, `deps.clean`…: they change `deps/` or
/// `mix.lock`. `deps.compile` changes neither's sources.
pub fn changes_deps(kind: &ide_mix::jobs::JobKind) -> bool {
    let t = kind.task();
    t.starts_with("deps.") && t != "deps.compile"
}

/// Whether a changed path asks for a rebuild: `mix.lock` at the root (dependencies) or an
/// Elixir source outside the build output (`files`).
pub fn rebuild_for(root: &Path, path: &Path) -> Option<Reasons> {
    let rel = path.strip_prefix(root).ok()?;
    if rel == Path::new("mix.lock") {
        return Some(Reasons {
            deps: true,
            ..Reasons::default()
        });
    }
    let first = rel.components().next()?.as_os_str();
    if first == "_build" || first == ".git" {
        return None;
    }
    let ext = path.extension()?;
    (ext == "ex" || ext == "exs").then_some(Reasons {
        files: true,
        ..Reasons::default()
    })
}

// ---- Ctrl+T rows ---------------------------------------------------------------------------

/// The symbol picker's rows for `t`: modules, functions, macros, types and callbacks
/// (tests and `describe`s are in the TESTS view), the project's before `deps/`'s. Each
/// row's detail is its file's root-relative path (one string per file, shared).
pub fn symbol_items(
    t: &SymbolTable,
    root: &Path,
) -> (Arc<[PickerItem]>, Arc<ide_search::Candidates>) {
    // Per file: the detail text and the path, shared by the file's rows (one allocation
    // per row remains: its label).
    let files: Vec<(SharedString, Arc<Path>)> = t
        .files()
        .iter()
        .map(|f| {
            let rel = f.path.strip_prefix(root).unwrap_or(&f.path);
            (
                SharedString::from(rel.to_string_lossy().replace('\\', "/")),
                Arc::from(f.path.as_path()),
            )
        })
        .collect();
    let rows = t.candidates();
    let shown = |c: &&Candidate| !matches!(c.kind, CandidateKind::Describe | CandidateKind::Test);
    let n = rows.iter().filter(shown).count();
    let mut cands = ide_search::Candidates::with_capacity(n, n * 28);
    let mut items = Vec::with_capacity(n);
    let mut label = String::new();
    for dep in [false, true] {
        for c in rows.iter().filter(shown).filter(|c| c.is_dependency == dep) {
            t.label_into(c, &mut label);
            cands.push(ide_search::CandidateKind::Symbol, &label);
            items.push(PickerItem {
                label_start: 0,
                label: SharedString::from(label.clone()),
                detail: files[c.file.0 as usize].0.clone(),
                right: SharedString::new_static(""),
                badge: badge(c.kind),
                payload: Payload::Symbol(files[c.file.0 as usize].1.clone(), c.line),
                disabled: None,
            });
        }
    }
    (Arc::from(items), Arc::new(cands))
}

fn badge(k: CandidateKind) -> &'static str {
    match k {
        CandidateKind::Module | CandidateKind::Protocol | CandidateKind::Impl => "M",
        CandidateKind::PrivateFunction => "p",
        CandidateKind::Macro | CandidateKind::PrivateMacro => "m",
        CandidateKind::Type => "t",
        CandidateKind::Callback => "c",
        _ => "f",
    }
}

fn file_modules(t: &SymbolTable) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = t
        .candidates()
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind.is_module())
        .map(|(i, c)| (c.file.0, i as u32))
        .collect();
    v.sort_unstable();
    v
}

// ---- Syntactic go to definition ------------------------------------------------------------

/// A syntactic definition target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// File.
    pub path: PathBuf,
    /// 0-based line of the name.
    pub line: u32,
    /// 0-based byte column of the name.
    pub col: u32,
}

/// The dotted name around byte `at` of `text` and its byte range, cut after the segment
/// holding `at` (`Foo.Bar` for the cursor on `Bar` of `Foo.Bar.baz`), and whether a `(`
/// follows the full name. `None` when `at` is not on a name.
pub fn token_at(
    before: impl Iterator<Item = char>,
    after: impl Iterator<Item = char>,
    at: usize,
) -> Option<(String, std::ops::Range<usize>, bool)> {
    let name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '?' | '!' | '.');
    let mut head: Vec<char> = before.take_while(|c| name_char(*c)).collect();
    head.reverse();
    let mut tail = String::new();
    let mut paren = false;
    let mut cut = None;
    for c in after {
        if name_char(c) {
            if c == '.' && cut.is_none() {
                cut = Some(tail.len());
            }
            tail.push(c);
        } else {
            paren = c == '(';
            break;
        }
    }
    let start = at - head.iter().map(|c| c.len_utf8()).sum::<usize>();
    let mut full: String = head.into_iter().collect();
    full.push_str(&tail[..cut.unwrap_or(tail.len())]);
    let s = full.trim_matches('.');
    if s.is_empty() || s.contains("..") {
        return None;
    }
    let lead = full.len() - full.trim_start_matches('.').len();
    // A `(` follows only the full name (not a segment cut out of it).
    let paren = paren && cut.is_none();
    Some((s.to_owned(), start + lead..start + lead + s.len(), paren))
}

/// Resolves `token` (from [`token_at`]) written in `here` at 0-based `line`: a module
/// (as written, `alias`ed, nested in a module of this file, `__MODULE__`), `Module.fun`, or
/// a local call `fun(` to a function of this file's modules. `source` gives the file's text
/// (read only for its `alias`es). Lookups only: microseconds.
pub fn resolve(
    p: &Published,
    here: &Path,
    token: &str,
    line: u32,
    call: bool,
    source: impl FnOnce() -> String,
) -> Option<Target> {
    let t = &p.table;
    let here_id = t.file_by_path(here);
    let segs: Vec<&str> = token.split('.').collect();
    let is_mod = |s: &str| s == "__MODULE__" || s.starts_with(|c: char| c.is_ascii_uppercase());
    let n_mod = segs.iter().take_while(|s| is_mod(s)).count();
    let fun = segs.get(n_mod).copied();
    if n_mod == 0 {
        // A local call: the innermost module of this file defining it.
        let (fun, id) = (fun?, here_id?);
        if !call || segs.len() > 1 {
            return None;
        }
        let mut mods = p.modules_of(id);
        mods.sort_by_key(|c| std::cmp::Reverse(c.line));
        return mods
            .iter()
            .filter(|m| m.line <= line)
            .chain(mods.iter().filter(|m| m.line > line))
            .find_map(|m| t.members(t.name(m.module), fun).first())
            .map(|c| target(t, c));
    }
    let written = segs[..n_mod].join(".");
    let module = expand_module(p, here_id, &written, line, source)?;
    if let Some(f) = fun.filter(|_| segs.len() == n_mod + 1)
        && let Some(c) = t.members(&module, f).first()
    {
        return Some(target(t, c));
    }
    t.module(&module)
        .iter()
        .find(|c| c.kind.is_module())
        .map(|c| target(t, c))
}

impl Published {
    /// A published index over `table` (finished), as a build would make it (tests).
    #[cfg(test)]
    pub fn for_tests(root: PathBuf, table: SymbolTable) -> Published {
        let (items, cands) = symbol_items(&table, &root);
        let file_modules = file_modules(&table);
        Published {
            root,
            table,
            file_modules,
            items,
            cands,
            generation: 1,
            report: Report::default(),
        }
    }

    /// Module rows defined in `file`.
    fn modules_of(&self, file: FileId) -> Vec<&Candidate> {
        let lo = self.file_modules.partition_point(|&(f, _)| f < file.0);
        let rows = self.table.candidates();
        self.file_modules[lo..]
            .iter()
            .take_while(|&&(f, _)| f == file.0)
            .map(|&(_, r)| &rows[r as usize])
            .collect()
    }

    /// The innermost module of `file` whose `defmodule` is at or above `line`.
    fn module_at(&self, file: FileId, line: u32) -> Option<&str> {
        self.modules_of(file)
            .into_iter()
            .filter(|m| m.line <= line)
            .max_by_key(|m| m.line)
            .map(|m| self.table.name(m.module))
    }
}

/// The full name `written` refers to, if the table has it: `__MODULE__` first, then an
/// `alias` of its first segment, then a module nested in one of this file's modules, then
/// the name as written.
fn expand_module(
    p: &Published,
    here: Option<FileId>,
    written: &str,
    line: u32,
    source: impl FnOnce() -> String,
) -> Option<String> {
    let t = &p.table;
    let exists = |m: &str| t.module(m).iter().any(|c| c.kind.is_module());
    let (first, rest) = match written.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (written, None),
    };
    let join = |head: &str| match rest {
        Some(r) => format!("{head}.{r}"),
        None => head.to_owned(),
    };
    if first == "__MODULE__" {
        let m = p.module_at(here?, line)?;
        return Some(join(m)).filter(|m| exists(m));
    }
    if let Some(full) = aliases(&source(), first, |l| here.and_then(|f| p.module_at(f, l)))
        .map(|a| join(&a))
        .filter(|m| exists(m))
    {
        return Some(full);
    }
    // `defmodule Inner` inside `defmodule Outer` aliases `Inner` to `Outer.Inner`.
    if let Some(id) = here {
        let suffix = format!(".{first}");
        if let Some(m) = p
            .modules_of(id)
            .into_iter()
            .map(|m| t.name(m.module))
            .find(|n| n.ends_with(&suffix))
        {
            let full = join(m);
            if exists(&full) {
                return Some(full);
            }
        }
    }
    exists(written).then(|| written.to_owned())
}

/// What `name` is an alias of in `src`: `alias A.B.Name`, `alias A.B.C, as: Name`,
/// `alias A.B.{Name, …}` (also over several lines), `alias __MODULE__.Name` (expanded with
/// `module_at(line)`). The last matching `alias` wins.
fn aliases<'m>(
    src: &str,
    name: &str,
    module_at: impl Fn(u32) -> Option<&'m str>,
) -> Option<String> {
    let mut found = None;
    let mut lines = src.lines().enumerate();
    while let Some((ln, l)) = lines.next() {
        let Some(rest) = l.trim_start().strip_prefix("alias ") else {
            continue;
        };
        let mut stmt = rest.trim().to_owned();
        if stmt.contains('{') && !stmt.contains('}') {
            for (_, more) in lines.by_ref() {
                stmt.push_str(more.trim());
                if more.contains('}') {
                    break;
                }
            }
        }
        let stmt = stmt.split('#').next().unwrap_or("").trim();
        let expand = |m: &str| -> Option<String> {
            match m.strip_prefix("__MODULE__") {
                Some(r) => module_at(ln as u32).map(|cur| format!("{cur}{r}")),
                None => Some(m.to_owned()),
            }
        };
        if let Some((base, inner)) = stmt.split_once(".{") {
            let inner = inner.split('}').next().unwrap_or("");
            for part in inner.split(',').map(str::trim) {
                if part.rsplit('.').next() == Some(name) {
                    found = expand(base).map(|b| format!("{b}.{part}"));
                }
            }
            continue;
        }
        let (target, alias_as) = match stmt.split_once(',') {
            Some((m, opts)) => {
                let as_name = opts
                    .split_once("as:")
                    .map(|(_, a)| a.trim().trim_end_matches(')').trim());
                (m.trim(), as_name)
            }
            None => (stmt.trim_end_matches(')').trim(), None),
        };
        let last = alias_as.unwrap_or_else(|| target.rsplit('.').next().unwrap_or(target));
        if last == name && target.contains('.') {
            found = expand(target);
        }
    }
    found
}

fn target(t: &SymbolTable, c: &Candidate) -> Target {
    Target {
        path: t.file(c.file).path.clone(),
        line: c.line,
        col: c.col,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn published(files: &[(&str, bool, &str)]) -> Published {
        let mut t = SymbolTable::new();
        for (path, dep, src) in files {
            let doc = ide_index::ParsedFile::new((*src).to_owned());
            t.add_file(
                Path::new(path).to_path_buf(),
                *dep,
                src.as_bytes(),
                doc.symbols(),
            );
        }
        t.finish();
        let file_modules = file_modules(&t);
        let (items, cands) = symbol_items(&t, Path::new("/p"));
        Published {
            root: "/p".into(),
            table: t,
            file_modules,
            items,
            cands,
            generation: 1,
            report: Report::default(),
        }
    }

    fn tok(src: &str, at: usize) -> Option<(String, std::ops::Range<usize>, bool)> {
        token_at(src[..at].chars().rev(), src[at..].chars(), at)
    }

    #[test]
    fn tokens_are_cut_at_the_cursor_segment() {
        let s = "x = Foo.Bar.baz(1)";
        assert_eq!(tok(s, 5), Some(("Foo".into(), 4..7, false)));
        assert_eq!(tok(s, 9), Some(("Foo.Bar".into(), 4..11, false)));
        assert_eq!(tok(s, 13), Some(("Foo.Bar.baz".into(), 4..15, true)));
        assert_eq!(tok(s, 15), Some(("Foo.Bar.baz".into(), 4..15, true)));
        assert_eq!(tok("a + b", 2), None);
        assert_eq!(tok("Foo.", 4), Some(("Foo".into(), 0..3, false)));
        assert_eq!(tok("valid?(x)", 3), Some(("valid?".into(), 0..6, true)));
    }

    const ACCOUNTS: &str = "defmodule MyApp.Accounts do\n  def get_user(id), do: id\n  defp \
                            local(x), do: x\n  defmodule Inner do\n    def f, do: 1\n  end\nend\n";
    const WEB: &str = "defmodule MyApp.Web do\n  alias MyApp.Accounts\n  alias MyApp.{Repo, \
                       Other}\n  alias MyApp.Accounts.Inner, as: In\n  def show, do: \
                       Accounts.get_user(1)\n  def helper(x), do: x\n  def run, do: helper(2)\nend\n";
    const REPO: &str = "defmodule MyApp.Repo do\n  def all, do: []\nend\n";
    const DEP: &str = "defmodule Phoenix.Controller do\n  defmacro __using__(_), do: nil\n  def \
                       json(conn, data), do: {conn, data}\nend\n";

    fn fixture() -> Published {
        published(&[
            ("/p/lib/accounts.ex", false, ACCOUNTS),
            ("/p/lib/web.ex", false, WEB),
            ("/p/lib/repo.ex", false, REPO),
            ("/p/deps/phoenix/lib/controller.ex", true, DEP),
        ])
    }

    fn at(p: &Published, here: &str, token: &str, line: u32, call: bool) -> Option<(String, u32)> {
        let src = match here {
            "/p/lib/web.ex" => WEB,
            "/p/lib/accounts.ex" => ACCOUNTS,
            _ => "",
        };
        resolve(p, Path::new(here), token, line, call, || src.to_owned())
            .map(|t| (t.path.to_string_lossy().into_owned(), t.line))
    }

    #[test]
    fn modules_resolve_as_written_aliased_nested_and_current() {
        let p = fixture();
        let web = "/p/lib/web.ex";
        assert_eq!(
            at(&p, web, "MyApp.Repo", 4, false),
            Some(("/p/lib/repo.ex".into(), 0))
        );
        assert_eq!(
            at(&p, web, "Accounts", 4, false),
            Some(("/p/lib/accounts.ex".into(), 0))
        );
        assert_eq!(
            at(&p, web, "Repo", 4, false),
            Some(("/p/lib/repo.ex".into(), 0))
        );
        assert_eq!(
            at(&p, web, "In", 4, false),
            Some(("/p/lib/accounts.ex".into(), 3))
        );
        assert_eq!(
            at(&p, web, "Phoenix.Controller", 4, false),
            Some(("/p/deps/phoenix/lib/controller.ex".into(), 0))
        );
        let acc = "/p/lib/accounts.ex";
        assert_eq!(at(&p, acc, "Inner", 1, false), Some((acc.into(), 3)));
        assert_eq!(at(&p, acc, "__MODULE__", 1, false), Some((acc.into(), 0)));
        assert_eq!(at(&p, web, "Missing", 4, false), None);
        assert_eq!(at(&p, web, "Other", 4, false), None);
    }

    #[test]
    fn functions_resolve_qualified_and_local() {
        let p = fixture();
        let web = "/p/lib/web.ex";
        assert_eq!(
            at(&p, web, "Accounts.get_user", 4, true),
            Some(("/p/lib/accounts.ex".into(), 1))
        );
        assert_eq!(
            at(&p, web, "Phoenix.Controller.json", 4, true),
            Some(("/p/deps/phoenix/lib/controller.ex".into(), 2))
        );
        // Unknown function: the module.
        assert_eq!(
            at(&p, web, "MyApp.Repo.nope", 4, true),
            Some(("/p/lib/repo.ex".into(), 0))
        );
        assert_eq!(at(&p, web, "helper", 6, true), Some((web.into(), 5)));
        // A bare word that is not a call stays unresolved (variables).
        assert_eq!(at(&p, web, "helper", 6, false), None);
    }

    #[test]
    fn alias_forms() {
        let cur = |_| Some("Outer.Mod");
        let src = "alias A.B.C\nalias A.D, as: E\nalias A.{F, G.H}\nalias X.{\n  Y,\n  Z\n}\n\
                   alias __MODULE__.Sub\n  alias Q.R # comment\n";
        assert_eq!(aliases(src, "C", cur).as_deref(), Some("A.B.C"));
        assert_eq!(aliases(src, "E", cur).as_deref(), Some("A.D"));
        assert_eq!(aliases(src, "D", cur), None);
        assert_eq!(aliases(src, "F", cur).as_deref(), Some("A.F"));
        assert_eq!(aliases(src, "H", cur).as_deref(), Some("A.G.H"));
        assert_eq!(aliases(src, "Z", cur).as_deref(), Some("X.Z"));
        assert_eq!(aliases(src, "Sub", cur).as_deref(), Some("Outer.Mod.Sub"));
        assert_eq!(aliases(src, "R", cur).as_deref(), Some("Q.R"));
    }

    #[test]
    fn picker_rows_put_the_project_first_and_skip_tests() {
        let p = published(&[
            (
                "/p/deps/d/lib/d.ex",
                true,
                "defmodule D do\n  def a, do: 1\nend\n",
            ),
            (
                "/p/test/t_test.exs",
                false,
                "defmodule TTest do\n  use ExUnit.Case\n  test \"x\" do\n  end\nend\n",
            ),
            (
                "/p/lib/z.ex",
                false,
                "defmodule Z do\n  defp b, do: 1\nend\n",
            ),
        ]);
        let labels: Vec<&str> = p.items.iter().map(|i| i.label.as_ref()).collect();
        assert_eq!(labels, ["TTest", "Z", "Z.b/0", "D", "D.a/0"]);
        assert_eq!(p.items[2].badge, "p");
        assert_eq!(p.items[3].detail.as_ref(), "deps/d/lib/d.ex");
        assert_eq!(p.cands.len(), p.items.len());
    }

    #[test]
    fn the_worker_builds_from_the_caches_and_rebuilds_on_request() {
        let t = std::env::temp_dir().join(format!("iridis-windex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let root = t.join("proj");
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::create_dir_all(root.join("deps/dep/lib")).unwrap();
        std::fs::write(
            root.join("lib/a.ex"),
            "defmodule A do\n  def f, do: 1\nend\n",
        )
        .unwrap();
        std::fs::write(root.join("deps/dep/lib/d.ex"), "defmodule D do\nend\n").unwrap();
        // Older than the racy window, so the project entry holds the file.
        let old = std::time::SystemTime::now() - Duration::from_secs(60);
        for f in ["lib/a.ex", "deps/dep/lib/d.ex"] {
            std::fs::File::options()
                .write(true)
                .open(root.join(f))
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let cache = DepCache::new(Some(t.join("cache"))).with_project_cache(true);
        let w = Worker::start_with(root.clone(), cache).unwrap();
        w.request(Reasons {
            open: true,
            ..Reasons::default()
        });
        let p1 = w.results.recv_blocking().unwrap().unwrap();
        assert_eq!(p1.generation, 1);
        assert_eq!(p1.report.reason, "open");
        assert!(!p1.table.module("A").is_empty() && !p1.table.module("D").is_empty());
        assert_eq!(p1.report.cache.project_misses, 1);
        assert!(w.wait_idle(Duration::from_secs(10)), "writes finish");
        w.request(Reasons {
            files: true,
            ..Reasons::default()
        });
        let p2 = w.results.recv_blocking().unwrap().unwrap();
        assert_eq!((p2.generation, p2.report.reason), (2, "files"));
        assert_eq!(p2.report.cache.project_hits, 1);
        assert_eq!(p2.report.cache.scanned_files, 0, "{}", p2.report.line());
        assert_eq!(p2.items.len(), p1.items.len());
        assert!(w.wait_idle(Duration::from_secs(10)));
        drop(w);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn rebuild_triggers() {
        let root = Path::new("/p");
        assert_eq!(
            rebuild_for(root, Path::new("/p/mix.lock")).map(|r| r.deps),
            Some(true)
        );
        assert_eq!(
            rebuild_for(root, Path::new("/p/lib/a.ex")).map(|r| r.files),
            Some(true)
        );
        assert_eq!(
            rebuild_for(root, Path::new("/p/apps/x/mix.exs")).map(|r| r.files),
            Some(true)
        );
        assert_eq!(rebuild_for(root, Path::new("/p/_build/dev/x.ex")), None);
        assert_eq!(rebuild_for(root, Path::new("/p/README.md")), None);
        assert_eq!(rebuild_for(root, Path::new("/q/lib/a.ex")), None);
        use ide_mix::jobs::JobKind;
        assert!(changes_deps(&JobKind::DepsGet));
        assert!(changes_deps(&JobKind::Task("deps.update".into())));
        assert!(!changes_deps(&JobKind::DepsCompile));
        assert!(!changes_deps(&JobKind::Compile));
    }
}
