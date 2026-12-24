//! The test catalog: one tree of every test the IDE knows, from source and from runs
//! (ticket D-01, spec TE-01/TE-02/TE-03, §8.6 TestCase; ADR 0252).
//!
//! - **Static facts** come from [`Catalog::discover_file`] ([`crate::discovery`]): modules,
//!   `describe` blocks, tests, tags, and placeholders for tests generated at compile time
//!   (interpolated names, `doctest`).
//! - **Runtime facts** come from runs: [`Catalog::begin_run`], [`Catalog::apply`] for each
//!   event (after the run's own [`TestRun`] model applied it), [`Catalog::finish_run`].
//!   Tests a run reports that discovery did not know are added as *runtime-discovered*
//!   ([`Node::origin`]); those with no file or line are [`Location::Unmapped`].
//!
//! Invariants:
//! - **Identity.** A test is app + module + ExUnit test name (unique per module in ExUnit).
//!   Its [`NodeId`] is stable for the catalog's lifetime: rediscovering an edited file keeps
//!   the node (and its last result) of every test whose identity is unchanged; lines are
//!   attributes, updated in place. A renamed test is a new identity.
//! - **Results.** A node's [`Node::result`] is the latest *finished* result (passed,
//!   failed, invalid, skipped). An excluded or not-run report from a later run never
//!   replaces it, and neither does an interrupted one from a cancelled run, so a cancelled
//!   or blocked rerun keeps the prior failure (TE-03), and a cancelled run is never a pass.
//!   A test running when its VM halted or crashed (the run ended `Interrupted`, or
//!   `Incomplete`) is interrupted, replacing its earlier result (ADR 1311); one running when
//!   another test file failed to compile (`StartupFailed`) keeps it (ADR 1345). Failure
//!   data is shared with the run model (`Arc`), not copied.
//! - **Cost.** For a test the catalog already knows, [`Catalog::apply`] performs hash
//!   lookups on interned IDs and allocates nothing.
//! - Node IDs are never reused; removed nodes stay as tombstones ([`Node::alive`] false).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ide_index::{Interner, NameId};

use crate::discovery::{Discoverer, StaticKind};
use crate::event::{Event, TestResult, TestState};
use crate::model::{Outcome, RunRequest, Status, TestRun, relative_slash};

/// A node of the catalog (module, describe, test or generator placeholder).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u32);

/// An application (one for a single-app project; the children of an umbrella).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AppId(pub u32);

/// A test file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

/// A run the catalog took results from, in start order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RunSeq(pub u32);

/// What a node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    /// A test module.
    Module,
    /// A `describe` block.
    Describe,
    /// A test.
    Test,
    /// A `doctest` declaration: its tests are generated at compile time and appear as
    /// runtime-discovered children ([`Node::generator`]).
    Doctest,
    /// A test with an interpolated name (generated, usually in a comprehension): its real
    /// tests appear as runtime-discovered children.
    Generated,
}

/// Where a node's facts came from (spec TE-01, Law 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Seen in source only (syntactic).
    Static,
    /// Seen in source and reported by a run.
    Both,
    /// Reported by a run only: *runtime-discovered*.
    Runtime,
}

/// Where a node is in the source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Location {
    /// File and 1-based line.
    Line(FileId, u32),
    /// The file is known, the line is not.
    File(FileId),
    /// The run reported neither (spec TE-01: "tests that cannot be mapped to a source
    /// location say so").
    Unmapped,
}

/// A result's status, without payload (reasons are in [`LastResult::result`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultStatus {
    /// Passed.
    Passed,
    /// Failed.
    Failed,
    /// `setup_all` failed.
    Invalid,
    /// `@tag :skip`.
    Skipped,
    /// Excluded by a filter (only kept when the test has no earlier result).
    Excluded,
    /// Was running when its run ended. When its VM died while it ran (the run ended
    /// `Interrupted` or `Incomplete`) it replaces the earlier result (ADR 1311); from a
    /// cancelled run or a startup failure it is only kept when there is no earlier result
    /// (ADRs 0252, 1345).
    Interrupted,
    /// Announced but never started (only kept when there is no earlier result).
    NotRun,
    /// A state this host does not know.
    Unknown,
}

impl ResultStatus {
    /// True for failed and invalid.
    pub fn is_failure(self) -> bool {
        matches!(self, ResultStatus::Failed | ResultStatus::Invalid)
    }

    /// True if this status replaces an earlier result (the test actually finished).
    fn finished(self) -> bool {
        matches!(
            self,
            ResultStatus::Passed
                | ResultStatus::Failed
                | ResultStatus::Invalid
                | ResultStatus::Skipped
                | ResultStatus::Unknown
        )
    }
}

/// The latest result of a test.
#[derive(Clone, Debug)]
pub struct LastResult {
    /// The run it came from.
    pub run: RunSeq,
    /// Index of the test in that run's [`TestRun::tests`].
    pub record: u32,
    /// Status.
    pub status: ResultStatus,
    /// Duration, µs.
    pub time_us: u64,
    /// The finished event (failures, logs, tags, formatted text), shared with the run.
    pub result: Option<Arc<TestResult>>,
    /// The file's version ([`FileEntry::version`]) when the run started; differs from the
    /// current version when the file changed since (show the result as outdated).
    pub source_version: u64,
}

/// What a test is doing in a run that is in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Live {
    /// Announced by its module in run `RunSeq`; not started.
    Pending(RunSeq),
    /// Running in run `RunSeq`.
    Running(RunSeq),
}

/// One node.
#[derive(Clone, Debug)]
pub struct Node {
    /// What it is.
    pub kind: NodeKind,
    /// Its application.
    pub app: AppId,
    /// Enclosing module (for a describe or test) or describe (for a test in one), or the
    /// generator placeholder's parent for runtime tests generated by it.
    pub parent: Option<NodeId>,
    /// For a runtime-discovered test: the `Doctest` or `Generated` placeholder that
    /// generated it (same file and line, or the module's doctest).
    pub generator: Option<NodeId>,
    /// Module name (interned; [`Catalog::str`]).
    pub module: NameId,
    /// Identity name: the module name, the describe name, the ExUnit test name, or a
    /// placeholder's label.
    pub name: NameId,
    /// Display label: the test name as written (without `test ` and the describe), the
    /// describe name, the module name, or a placeholder's text.
    pub label: NameId,
    /// Where it is.
    pub location: Location,
    /// Last line of its block (static nodes).
    pub end_line: Option<u32>,
    /// Origin.
    pub origin: Origin,
    /// Static kind (from discovery), when seen in source.
    pub static_kind: Option<StaticKind>,
    /// Tags `(key, value)` as written in source (`(slow, true)`; a non-literal tag has the
    /// key [`NameId::NONE`]); after a run, the run's tags are in the result.
    pub tags: Vec<(NameId, NameId)>,
    /// The latest finished result.
    pub result: Option<LastResult>,
    /// What it is doing in a run in progress.
    pub live: Option<Live>,
    /// A run that started its module did not list this static test: the static name does
    /// not match what ExUnit registered (or the test is defined conditionally).
    pub missing_at_runtime: bool,
    /// False once removed (tombstone).
    pub alive: bool,
    /// Last run that reported it.
    seen_in: Option<RunSeq>,
    /// Present in the latest static discovery of its file.
    in_source: bool,
}

impl Node {
    /// The file, if known.
    pub fn file(&self) -> Option<FileId> {
        match self.location {
            Location::Line(f, _) | Location::File(f) => Some(f),
            Location::Unmapped => None,
        }
    }

    /// The 1-based line, if known.
    pub fn line(&self) -> Option<u32> {
        match self.location {
            Location::Line(_, l) => Some(l),
            _ => None,
        }
    }

    /// True for a test node (not a module, describe or placeholder).
    pub fn is_test(&self) -> bool {
        self.kind == NodeKind::Test
    }
}

/// An application of the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// Mix app name.
    pub name: String,
    /// Absolute directory (where `mix test` runs for this app).
    pub dir: PathBuf,
    /// Test directories, absolute.
    pub test_dirs: Vec<PathBuf>,
}

/// A test file.
#[derive(Clone, Debug)]
pub struct FileEntry {
    /// Absolute path.
    pub path: PathBuf,
    /// Its application.
    pub app: AppId,
    /// Path relative to the app directory, `/` separators (what `mix test` takes there).
    pub rel: String,
    /// Content hash of the last discovered text (xxh3), 0 if never discovered.
    pub version: u64,
    /// Whether discovery has read it (false for files known only from runs).
    pub discovered: bool,
    /// Syntax problems at the last discovery.
    pub syntax_errors: u32,
    nodes: Vec<NodeId>,
}

/// A run the catalog followed.
#[derive(Clone, Debug)]
pub struct RunInfo {
    /// The run's model ID ([`TestRun::run_id`]).
    pub run_id: u64,
    /// What ran.
    pub request: RunRequest,
    /// Why it ran.
    pub reason: RunReason,
    /// When [`Catalog::begin_run`] was called.
    pub started: SystemTime,
    /// The outcome, once finished.
    pub outcome: Option<Outcome>,
    /// The seed of each suite (several for an umbrella run from the root).
    pub seeds: Vec<u64>,
    suite_apps: Vec<Option<AppId>>,
    file_versions: Vec<u64>,
}

/// Why a run ran (for labels such as "stale run").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunReason {
    /// The user asked (gutter, tree, palette, rerun action).
    User,
    /// `mix test --stale` after a save (D-04).
    Stale,
}

/// A row of [`Catalog::tree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// An application (umbrella projects; one row for single-app projects too).
    App(AppId),
    /// A test file.
    File(FileId),
    /// A node, with its nesting depth below the file (0 = module).
    Node(NodeId, u8),
    /// Runtime-discovered nodes without a file, under their app.
    Unmapped(AppId),
}

/// Key kinds of the identity map.
const K_MODULE: u8 = 0;
const K_DESCRIBE: u8 = 1;
const K_TEST: u8 = 2;
const K_DOCTEST: u8 = 3;
const K_GENERATED: u8 = 4;
const K_INEXACT: u8 = 5;

type Key = (u32, u8, NameId, NameId);

/// The catalog. See the module docs.
#[derive(Debug)]
pub struct Catalog {
    root: PathBuf,
    umbrella: bool,
    apps: Vec<AppEntry>,
    files: Vec<FileEntry>,
    file_index: HashMap<PathBuf, FileId>,
    nodes: Vec<Node>,
    index: HashMap<Key, NodeId>,
    names: Interner,
    runs: Vec<RunInfo>,
    structure_version: u64,
    results_version: u64,
}

impl Catalog {
    /// An empty catalog for the project at `root` with `apps` (one app at `root` for a
    /// single-app project). `umbrella` says whether `root` is an umbrella root.
    pub fn new(root: impl Into<PathBuf>, umbrella: bool, apps: Vec<AppEntry>) -> Self {
        Self {
            root: root.into(),
            umbrella,
            apps,
            files: Vec::new(),
            file_index: HashMap::new(),
            nodes: Vec::new(),
            index: HashMap::new(),
            names: Interner::new(),
            runs: Vec::new(),
            structure_version: 0,
            results_version: 0,
        }
    }

    /// A catalog for an application model (provisional or probed).
    pub fn from_project(model: &ide_mix::project::ProjectModel) -> Self {
        let apps = model
            .apps
            .iter()
            .map(|a| AppEntry {
                name: a.name.clone(),
                dir: a.dir.clone(),
                test_dirs: if a.test_paths.is_empty() {
                    vec![a.dir.join("test")]
                } else {
                    a.test_paths.iter().map(|p| a.dir.join(p)).collect()
                },
            })
            .collect();
        Self::new(model.root.clone(), model.umbrella, apps)
    }

    /// The project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the project is an umbrella.
    pub fn is_umbrella(&self) -> bool {
        self.umbrella
    }

    /// The applications.
    pub fn apps(&self) -> &[AppEntry] {
        &self.apps
    }

    /// An application.
    pub fn app(&self, id: AppId) -> &AppEntry {
        &self.apps[id.0 as usize]
    }

    /// The application named `name`.
    pub fn app_named(&self, name: &str) -> Option<AppId> {
        self.apps
            .iter()
            .position(|a| a.name == name)
            .map(|i| AppId(i as u32))
    }

    /// The application whose directory contains `path` (deepest match).
    pub fn app_of(&self, path: &Path) -> Option<AppId> {
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, a)| path.starts_with(&a.dir))
            .max_by_key(|(_, a)| a.dir.components().count())
            .map(|(i, _)| AppId(i as u32))
    }

    /// The files.
    pub fn files(&self) -> &[FileEntry] {
        &self.files
    }

    /// A file.
    pub fn file(&self, id: FileId) -> &FileEntry {
        &self.files[id.0 as usize]
    }

    /// The file at `path`.
    pub fn file_id(&self, path: &Path) -> Option<FileId> {
        self.file_index.get(path).copied()
    }

    /// Every node, tombstones included (check [`Node::alive`]).
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// A node.
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    /// Interned text.
    pub fn str(&self, id: NameId) -> &str {
        if id == NameId::NONE {
            ""
        } else {
            self.names.resolve(id)
        }
    }

    /// The runs followed, in start order.
    pub fn runs(&self) -> &[RunInfo] {
        &self.runs
    }

    /// A run.
    pub fn run(&self, seq: RunSeq) -> &RunInfo {
        &self.runs[seq.0 as usize]
    }

    /// Bumped whenever nodes are added, removed or moved (rebuild the tree).
    pub fn structure_version(&self) -> u64 {
        self.structure_version
    }

    /// Bumped whenever a result or live state changes (repaint statuses).
    pub fn results_version(&self) -> u64 {
        self.results_version
    }

    /// The test with this identity.
    pub fn find_test(&self, app: AppId, module: &str, name: &str) -> Option<NodeId> {
        let key = (
            app.0,
            K_TEST,
            self.names.get(module)?,
            self.names.get(name)?,
        );
        self.index
            .get(&key)
            .copied()
            .filter(|&id| self.node(id).alive)
    }

    /// Alive tests whose latest result is a failure, in node order.
    pub fn failures(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.iter().enumerate().filter_map(|(i, n)| {
            (n.alive && n.result.as_ref().is_some_and(|r| r.status.is_failure()))
                .then_some(NodeId(i as u32))
        })
    }

    /// Whether `node`'s result came from an older version of its file.
    pub fn result_outdated(&self, node: NodeId) -> bool {
        let n = self.node(node);
        match (&n.result, n.file()) {
            (Some(r), Some(f)) => r.source_version != self.file(f).version,
            _ => false,
        }
    }

    // ---- discovery --------------------------------------------------------------------

    /// Lists the test files of every app (`*_test.exs` below its test directories,
    /// recursively, sorted) without reading them.
    pub fn list_test_files(&self) -> Vec<(AppId, PathBuf)> {
        let mut out = Vec::new();
        for (i, a) in self.apps.iter().enumerate() {
            let mut files = Vec::new();
            for d in &a.test_dirs {
                walk_tests(d, &mut files);
            }
            files.sort();
            files.dedup();
            out.extend(files.into_iter().map(|f| (AppId(i as u32), f)));
        }
        out
    }

    /// Discovers every test file of every app ([`Catalog::list_test_files`]), reading each
    /// once into a reused buffer. Returns the number of files read.
    pub fn discover_all(&mut self, d: &mut Discoverer) -> usize {
        let mut buf = Vec::new();
        let files = self.list_test_files();
        let mut n = 0;
        for (_, path) in files {
            buf.clear();
            if read_into(&path, &mut buf).is_ok() {
                self.discover_file(d, &path, &buf);
                n += 1;
            }
        }
        n
    }

    /// (Re)discovers the file at `path` (absolute) from `src`: the saved file or an open
    /// buffer's text. Keeps every unchanged identity and its result; adds new tests;
    /// removes tests no longer in the source (runtime-discovered tests stay until a run
    /// stops reporting them). A file outside every app is attributed to the first app.
    pub fn discover_file(&mut self, d: &mut Discoverer, path: &Path, src: &[u8]) -> FileId {
        let fid = self.ensure_file(path);
        let version = xxhash_rust::xxh3::xxh3_64(src);
        if self.files[fid.0 as usize].discovered && self.files[fid.0 as usize].version == version {
            return fid;
        }
        let app = self.files[fid.0 as usize].app;
        let ft = d.discover(src);
        let mut file_nodes = std::mem::take(&mut self.files[fid.0 as usize].nodes);
        let was_static: Vec<bool> = file_nodes
            .iter()
            .map(|&n| {
                let node = &mut self.nodes[n.0 as usize];
                let s = node.in_source;
                node.in_source = false;
                s
            })
            .collect();
        let mut module_nodes: Vec<NodeId> = Vec::with_capacity(ft.modules.len());
        for m in &ft.modules {
            let name = self.names.intern(ft.str(m.name));
            let id = self.upsert(
                (app.0, K_MODULE, NameId::NONE, name),
                NodeKind::Module,
                app,
                name,
                name,
                name,
                None,
            );
            self.place_static(id, fid, m.line, m.end_line, None, &mut file_nodes);
            module_nodes.push(id);
        }
        let mut describe_nodes: Vec<NodeId> = Vec::with_capacity(ft.describes.len());
        for dsc in &ft.describes {
            let module = module_nodes[dsc.module as usize];
            let mname = self.nodes[module.0 as usize].name;
            let name = self.names.intern(ft.str(dsc.name));
            let id = self.upsert(
                (app.0, K_DESCRIBE, mname, name),
                NodeKind::Describe,
                app,
                mname,
                name,
                name,
                Some(module),
            );
            self.place_static(id, fid, dsc.line, dsc.end_line, None, &mut file_nodes);
            describe_nodes.push(id);
        }
        for t in &ft.tests {
            let module = module_nodes[t.module as usize];
            let mname = self.nodes[module.0 as usize].name;
            let parent = t.describe.map_or(module, |d| describe_nodes[d as usize]);
            let label = self.names.intern(ft.str(t.label));
            let (kk, kind, name) = match (t.kind, t.name) {
                (StaticKind::Test | StaticKind::NotImplemented, Some(n)) => {
                    (K_TEST, NodeKind::Test, self.names.intern(ft.str(n)))
                }
                (StaticKind::Doctest, _) => (K_DOCTEST, NodeKind::Doctest, label),
                (StaticKind::Generated, _) => (K_GENERATED, NodeKind::Generated, label),
                _ => (K_INEXACT, NodeKind::Test, label),
            };
            let id = self.upsert(
                (app.0, kk, mname, name),
                kind,
                app,
                mname,
                name,
                label,
                Some(parent),
            );
            let mut tags = std::mem::take(&mut self.nodes[id.0 as usize].tags);
            tags.clear();
            for g in ft.tags_of(t) {
                let k = g.key.map_or(NameId::NONE, |k| self.names.intern(ft.str(k)));
                let v = self.names.intern(ft.str(g.value));
                tags.push((k, v));
            }
            self.nodes[id.0 as usize].tags = tags;
            self.place_static(id, fid, t.line, t.end_line, Some(t.kind), &mut file_nodes);
        }
        // Removals: nodes of this file that were in source and are not any more.
        let mut kept = Vec::with_capacity(file_nodes.len());
        for (i, &n) in file_nodes.iter().enumerate() {
            let node = &self.nodes[n.0 as usize];
            let gone = !node.in_source
                && (i < was_static.len() && was_static[i] || node.origin == Origin::Static);
            if gone {
                self.remove(n);
            } else {
                if !node.in_source && node.origin == Origin::Both {
                    self.nodes[n.0 as usize].origin = Origin::Runtime;
                }
                kept.push(n);
            }
        }
        kept.sort_unstable();
        kept.dedup();
        let f = &mut self.files[fid.0 as usize];
        f.nodes = kept;
        f.version = version;
        f.discovered = true;
        f.syntax_errors = ft.syntax_errors;
        self.structure_version += 1;
        fid
    }

    /// Forgets a deleted file's static tests (runtime-discovered ones stay until a run).
    pub fn remove_file(&mut self, path: &Path) {
        let Some(fid) = self.file_id(path) else {
            return;
        };
        let nodes = std::mem::take(&mut self.files[fid.0 as usize].nodes);
        let mut kept = Vec::new();
        for n in nodes {
            if self.nodes[n.0 as usize].origin == Origin::Runtime {
                kept.push(n);
            } else {
                self.remove(n);
            }
        }
        let f = &mut self.files[fid.0 as usize];
        f.nodes = kept;
        f.discovered = false;
        f.version = 0;
        self.structure_version += 1;
    }

    fn ensure_file(&mut self, path: &Path) -> FileId {
        if let Some(&id) = self.file_index.get(path) {
            return id;
        }
        let app = self.app_of(path).unwrap_or(AppId(0));
        let base = self.apps.get(app.0 as usize).map(|a| a.dir.as_path());
        let id = FileId(self.files.len() as u32);
        self.files.push(FileEntry {
            path: path.to_owned(),
            app,
            rel: relative_slash(path, base),
            version: 0,
            discovered: false,
            syntax_errors: 0,
            nodes: Vec::new(),
        });
        self.file_index.insert(path.to_owned(), id);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert(
        &mut self,
        key: Key,
        kind: NodeKind,
        app: AppId,
        module: NameId,
        name: NameId,
        label: NameId,
        parent: Option<NodeId>,
    ) -> NodeId {
        if let Some(&id) = self.index.get(&key) {
            let n = &mut self.nodes[id.0 as usize];
            n.parent = parent;
            n.label = label;
            if !n.alive {
                // A removed identity that comes back (moved between files, undone) keeps its
                // node and last result.
                n.alive = true;
                self.structure_version += 1;
            }
            return id;
        }
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            kind,
            app,
            parent,
            generator: None,
            module,
            name,
            label,
            location: Location::Unmapped,
            end_line: None,
            origin: Origin::Static,
            static_kind: None,
            tags: Vec::new(),
            result: None,
            live: None,
            missing_at_runtime: false,
            alive: true,
            seen_in: None,
            in_source: false,
        });
        self.index.insert(key, id);
        self.structure_version += 1;
        id
    }

    fn place_static(
        &mut self,
        id: NodeId,
        file: FileId,
        line: u32,
        end_line: u32,
        kind: Option<StaticKind>,
        file_nodes: &mut Vec<NodeId>,
    ) {
        let n = &mut self.nodes[id.0 as usize];
        if n.file() != Some(file) {
            if let Some(old) = n.file() {
                self.files[old.0 as usize].nodes.retain(|&x| x != id);
            }
            file_nodes.push(id);
        } else if !file_nodes.contains(&id) {
            file_nodes.push(id);
        }
        let n = &mut self.nodes[id.0 as usize];
        n.location = Location::Line(file, line);
        n.end_line = Some(end_line);
        n.in_source = true;
        n.static_kind = kind;
        n.origin = match n.origin {
            Origin::Runtime | Origin::Both if n.seen_in.is_some() => Origin::Both,
            _ => Origin::Static,
        };
    }

    fn remove(&mut self, id: NodeId) {
        let n = &mut self.nodes[id.0 as usize];
        if !n.alive {
            return;
        }
        n.alive = false;
        // The identity stays in the index: if it comes back, it gets this node again.
        n.live = None;
        self.structure_version += 1;
    }

    // ---- runs -------------------------------------------------------------------------

    /// Starts following a run of `request` (call before applying its first event).
    pub fn begin_run(&mut self, run_id: u64, request: &RunRequest, reason: RunReason) -> RunSeq {
        let seq = RunSeq(self.runs.len() as u32);
        self.runs.push(RunInfo {
            run_id,
            request: request.clone(),
            reason,
            started: SystemTime::now(),
            outcome: None,
            seeds: Vec::new(),
            suite_apps: Vec::new(),
            file_versions: self.files.iter().map(|f| f.version).collect(),
        });
        seq
    }

    /// Folds one event of run `seq` into the catalog; `model` is the run's own model,
    /// which has applied `event` already ([`crate::Run::next_event`] does). Returns the
    /// test node it touched, if any. Allocation-free for tests already known.
    pub fn apply(&mut self, seq: RunSeq, model: &TestRun, event: &Event) -> Option<NodeId> {
        match event {
            Event::SuiteStarted(info) => {
                let suite = model.suites.len().saturating_sub(1);
                let app = info
                    .app
                    .as_deref()
                    .and_then(|a| self.app_named(a))
                    .or_else(|| {
                        model
                            .suites
                            .get(suite)
                            .and_then(|s| self.app_of(&s.app_dir))
                    });
                let r = &mut self.runs[seq.0 as usize];
                r.suite_apps.push(app);
                r.seeds.push(info.seed);
                None
            }
            Event::ModuleStarted(m) => {
                let app = self.suite_app(seq, model);
                let mut first = None;
                for d in &m.tests {
                    let id = self.resolve(
                        seq,
                        app,
                        &m.module,
                        &d.name,
                        d.describe.as_deref(),
                        m.file.as_deref(),
                        d.line,
                        d.name.starts_with("doctest "),
                    );
                    let n = &mut self.nodes[id.0 as usize];
                    n.live = Some(Live::Pending(seq));
                    first.get_or_insert(id);
                }
                if !m.truncated {
                    self.mark_missing(seq, &m.module, m.file.as_deref());
                }
                self.results_version += 1;
                first
            }
            Event::TestStarted(t) => {
                let app = self.suite_app(seq, model);
                let id = self.resolve(
                    seq,
                    app,
                    &t.module,
                    &t.name,
                    t.describe.as_deref(),
                    t.file.as_deref(),
                    t.line,
                    t.test_type.as_deref() == Some("doctest"),
                );
                self.nodes[id.0 as usize].live = Some(Live::Running(seq));
                self.results_version += 1;
                Some(id)
            }
            Event::TestFinished(r) => {
                let app = self.suite_app(seq, model);
                let t = &r.id;
                let id = self.resolve(
                    seq,
                    app,
                    &t.module,
                    &t.name,
                    t.describe.as_deref(),
                    t.file.as_deref(),
                    t.line,
                    t.test_type.as_deref() == Some("doctest"),
                );
                let status = match r.state {
                    TestState::Passed => ResultStatus::Passed,
                    TestState::Failed => ResultStatus::Failed,
                    TestState::Invalid(_) => ResultStatus::Invalid,
                    TestState::Skipped(_) => ResultStatus::Skipped,
                    TestState::Excluded(_) => ResultStatus::Excluded,
                    TestState::Unknown(_) => ResultStatus::Unknown,
                };
                let suite = model.suites.len().saturating_sub(1);
                let record = model
                    .find_index(suite, &t.module, &t.name)
                    .map_or(u32::MAX, |i| i as u32);
                let version = self.result_version(seq, id);
                let n = &mut self.nodes[id.0 as usize];
                n.live = None;
                if status.finished() || n.result.is_none() {
                    n.result = Some(LastResult {
                        run: seq,
                        record,
                        status,
                        time_us: r.time_us,
                        result: Some(Arc::clone(r)),
                        source_version: version,
                    });
                }
                self.results_version += 1;
                Some(id)
            }
            _ => None,
        }
    }

    /// Ends run `seq`: `model` is the run's final model ([`crate::RunEvent::Finished`]).
    /// Tests the run never started keep their earlier result; those with none get
    /// `NotRun`. A test still running at the end gets `Interrupted`. It replaces an earlier
    /// pass or failure when the run's VM died while the test ran (`Interrupted`: a
    /// `System.halt`, a crash) or the run lost its finish (`Incomplete`), because that
    /// earlier result is no longer what it does (ADR 1311). After a cancel (TE-03, ADR 0252)
    /// or a startup failure (Mix shut the suite down because another test file failed to
    /// compile, ADR 1345) it is kept only when there is no earlier result.
    pub fn finish_run(&mut self, seq: RunSeq, model: &TestRun) {
        self.runs[seq.0 as usize].outcome = model.outcome;
        // A cancel, or a shutdown because another file failed to compile, says nothing
        // about the test that was running.
        let says_nothing = matches!(
            model.outcome,
            Some(crate::Outcome::Cancelled | crate::Outcome::StartupFailed)
        );
        for (i, t) in model.tests().iter().enumerate() {
            let status = match t.status {
                Status::Interrupted => ResultStatus::Interrupted,
                Status::NotRun => ResultStatus::NotRun,
                _ => continue,
            };
            let app = self.runs[seq.0 as usize]
                .suite_apps
                .get(t.suite)
                .copied()
                .flatten()
                .unwrap_or(AppId(0));
            let Some(id) = self.find_test(app, &t.key.module, &t.key.name) else {
                continue;
            };
            let version = self.result_version(seq, id);
            let n = &mut self.nodes[id.0 as usize];
            let replaces = status == ResultStatus::Interrupted && !says_nothing;
            if n.result.is_none() || replaces {
                n.result = Some(LastResult {
                    run: seq,
                    record: i as u32,
                    status,
                    time_us: 0,
                    result: None,
                    source_version: version,
                });
            }
        }
        for n in &mut self.nodes {
            if matches!(n.live, Some(Live::Pending(s) | Live::Running(s)) if s == seq) {
                n.live = None;
            }
        }
        self.results_version += 1;
    }

    fn suite_app(&self, seq: RunSeq, model: &TestRun) -> AppId {
        let suite = model.suites.len().saturating_sub(1);
        self.runs[seq.0 as usize]
            .suite_apps
            .get(suite)
            .copied()
            .flatten()
            .unwrap_or(AppId(0))
    }

    fn result_version(&self, seq: RunSeq, id: NodeId) -> u64 {
        let versions = &self.runs[seq.0 as usize].file_versions;
        self.node(id)
            .file()
            .and_then(|f| versions.get(f.0 as usize).copied())
            .unwrap_or(0)
    }

    /// The node of a reported test: by identity; else an inexact static test at the same
    /// file and line (renamed to the runtime name); else a new runtime-discovered node.
    #[allow(clippy::too_many_arguments)]
    fn resolve(
        &mut self,
        seq: RunSeq,
        app: AppId,
        module: &str,
        name: &str,
        describe: Option<&str>,
        file: Option<&Path>,
        line: Option<u32>,
        doctest: bool,
    ) -> NodeId {
        if let (Some(m), Some(n)) = (self.names.get(module), self.names.get(name))
            && let Some(&id) = self.index.get(&(app.0, K_TEST, m, n))
        {
            let node = &mut self.nodes[id.0 as usize];
            if !node.alive {
                // Removed from source but still compiled into the run: it exists at runtime.
                node.alive = true;
                node.origin = Origin::Runtime;
                self.structure_version += 1;
            }
            self.seen(id, seq);
            return id;
        }
        self.resolve_slow(seq, app, module, name, describe, file, line, doctest)
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_slow(
        &mut self,
        seq: RunSeq,
        app: AppId,
        module: &str,
        name: &str,
        describe: Option<&str>,
        file: Option<&Path>,
        line: Option<u32>,
        doctest: bool,
    ) -> NodeId {
        let fid = file.map(|f| self.ensure_file(f));
        let mname = self.names.intern(module);
        let tname = self.names.intern(name);
        // An inexact static test at the same place takes the runtime name.
        if let (Some(f), Some(l)) = (fid, line) {
            let adopt = self.files[f.0 as usize].nodes.iter().copied().find(|&n| {
                let node = &self.nodes[n.0 as usize];
                node.alive
                    && node.module == mname
                    && node.static_kind == Some(StaticKind::Inexact)
                    && node.line() == Some(l)
            });
            if let Some(id) = adopt {
                let old = self.nodes[id.0 as usize].name;
                self.index.remove(&(app.0, K_INEXACT, mname, old));
                self.index.insert((app.0, K_TEST, mname, tname), id);
                let n = &mut self.nodes[id.0 as usize];
                n.name = tname;
                n.static_kind = Some(StaticKind::Test);
                self.seen(id, seq);
                self.structure_version += 1;
                return id;
            }
        }
        let module_node = match self.index.get(&(app.0, K_MODULE, NameId::NONE, mname)) {
            Some(&id) => id,
            None => {
                let id = self.upsert(
                    (app.0, K_MODULE, NameId::NONE, mname),
                    NodeKind::Module,
                    app,
                    mname,
                    mname,
                    mname,
                    None,
                );
                self.nodes[id.0 as usize].origin = Origin::Runtime;
                self.place_runtime(id, fid, None);
                id
            }
        };
        self.seen(module_node, seq);
        let parent = match describe {
            Some(d) => {
                let dname = self.names.intern(d);
                match self.index.get(&(app.0, K_DESCRIBE, mname, dname)) {
                    Some(&id) => id,
                    None => {
                        let id = self.upsert(
                            (app.0, K_DESCRIBE, mname, dname),
                            NodeKind::Describe,
                            app,
                            mname,
                            dname,
                            dname,
                            Some(module_node),
                        );
                        self.nodes[id.0 as usize].origin = Origin::Runtime;
                        self.place_runtime(id, fid, None);
                        id
                    }
                }
            }
            None => module_node,
        };
        let label = {
            let mut l = name.strip_prefix("test ").unwrap_or(name);
            if let Some(d) = describe {
                l = l
                    .strip_prefix(d)
                    .and_then(|x| x.strip_prefix(' '))
                    .unwrap_or(l);
            }
            self.names.intern(l)
        };
        // The generator: a placeholder at the same line, else the module's doctest.
        let generator = fid.and_then(|f| {
            let nodes = &self.files[f.0 as usize].nodes;
            let at_line = nodes.iter().copied().find(|&n| {
                let node = &self.nodes[n.0 as usize];
                node.alive
                    && node.module == mname
                    && matches!(node.kind, NodeKind::Generated | NodeKind::Doctest)
                    && line.is_some()
                    && node.line() == line
            });
            at_line.or_else(|| {
                doctest
                    .then(|| {
                        nodes.iter().copied().find(|&n| {
                            let node = &self.nodes[n.0 as usize];
                            node.alive && node.module == mname && node.kind == NodeKind::Doctest
                        })
                    })
                    .flatten()
            })
        });
        let id = self.upsert(
            (app.0, K_TEST, mname, tname),
            NodeKind::Test,
            app,
            mname,
            tname,
            label,
            Some(parent),
        );
        let n = &mut self.nodes[id.0 as usize];
        n.origin = Origin::Runtime;
        n.generator = generator;
        self.place_runtime(id, fid, line);
        self.seen(id, seq);
        id
    }

    fn place_runtime(&mut self, id: NodeId, file: Option<FileId>, line: Option<u32>) {
        self.nodes[id.0 as usize].location = match (file, line) {
            (Some(f), Some(l)) => Location::Line(f, l),
            (Some(f), None) => Location::File(f),
            _ => Location::Unmapped,
        };
        if let Some(f) = file {
            let nodes = &mut self.files[f.0 as usize].nodes;
            if let Err(pos) = nodes.binary_search(&id) {
                nodes.insert(pos, id);
            }
        }
    }

    fn seen(&mut self, id: NodeId, seq: RunSeq) {
        let n = &mut self.nodes[id.0 as usize];
        if n.seen_in != Some(seq) {
            n.seen_in = Some(seq);
            n.missing_at_runtime = false;
            if n.origin == Origin::Static {
                n.origin = Origin::Both;
            }
        }
    }

    /// After a complete `module_started`: static tests of the module (same file) that the
    /// run did not list are marked [`Node::missing_at_runtime`].
    fn mark_missing(&mut self, seq: RunSeq, module: &str, file: Option<&Path>) {
        let (Some(m), Some(f)) = (self.names.get(module), file.and_then(|f| self.file_id(f)))
        else {
            return;
        };
        let nodes = std::mem::take(&mut self.files[f.0 as usize].nodes);
        for &id in &nodes {
            let n = &mut self.nodes[id.0 as usize];
            if n.alive && n.kind == NodeKind::Test && n.module == m && n.in_source {
                n.missing_at_runtime = n.seen_in != Some(seq);
            }
        }
        self.files[f.0 as usize].nodes = nodes;
    }

    // ---- views ------------------------------------------------------------------------

    /// The tree in display order: apps by name; files by path; then each file's nodes
    /// nested (module → describe → test, by line; runtime tests after the placeholder that
    /// generated them); runtime nodes without a file under [`Row::Unmapped`].
    pub fn tree(&self, out: &mut Vec<Row>) {
        out.clear();
        let mut apps: Vec<usize> = (0..self.apps.len()).collect();
        apps.sort_by(|&a, &b| self.apps[a].name.cmp(&self.apps[b].name));
        let mut files: Vec<usize> = (0..self.files.len()).collect();
        files.sort_by(|&a, &b| self.files[a].rel.cmp(&self.files[b].rel));
        let mut nodes: Vec<NodeId> = Vec::new();
        for &a in &apps {
            out.push(Row::App(AppId(a as u32)));
            for &f in &files {
                let fe = &self.files[f];
                if fe.app.0 as usize != a {
                    continue;
                }
                nodes.clear();
                nodes.extend(fe.nodes.iter().copied().filter(|&n| self.node(n).alive));
                if nodes.is_empty() {
                    continue;
                }
                out.push(Row::File(FileId(f as u32)));
                nodes.sort_by_key(|&n| self.sort_key(n));
                for &n in &nodes {
                    out.push(Row::Node(n, self.depth(n)));
                }
            }
            let unmapped = self
                .nodes
                .iter()
                .any(|n| n.alive && n.app.0 as usize == a && n.location == Location::Unmapped);
            if unmapped {
                out.push(Row::Unmapped(AppId(a as u32)));
                for (i, n) in self.nodes.iter().enumerate() {
                    if n.alive && n.app.0 as usize == a && n.location == Location::Unmapped {
                        out.push(Row::Node(NodeId(i as u32), self.depth(NodeId(i as u32))));
                    }
                }
            }
        }
    }

    /// Nodes in source order within a file: the lines on the path from the module down to
    /// the node (a parent sorts before its children: lines are ≥ 1, missing levels 0);
    /// runtime tests take their generator's line and sort right after it.
    fn sort_key(&self, id: NodeId) -> [u32; 5] {
        let mut path = [id; 4];
        let mut n = 0;
        let mut cur = Some(id);
        while let Some(x) = cur {
            if n < path.len() {
                path[n] = x;
                n += 1;
            }
            cur = self.node(x).parent;
        }
        let mut key = [0u32; 5];
        for (i, slot) in key.iter_mut().take(n.min(3)).enumerate() {
            let node = self.node(path[n - 1 - i]);
            let own = node.generator.unwrap_or(path[n - 1 - i]);
            *slot = self.node(own).line().unwrap_or(u32::MAX);
        }
        key[3] = u32::from(self.node(id).generator.is_some());
        key[4] = id.0;
        key
    }

    fn depth(&self, id: NodeId) -> u8 {
        let mut d = 0u8;
        let mut p = self.node(id).parent;
        while let Some(x) = p {
            d = d.saturating_add(1);
            p = self.node(x).parent;
        }
        d
    }

    /// Alive test nodes in `file` whose line range contains `line` (1-based): the gutter's
    /// "run test at cursor"; innermost (largest start line) first.
    pub fn at_line(&self, file: FileId, line: u32) -> Vec<NodeId> {
        let mut v: Vec<NodeId> = self.files[file.0 as usize]
            .nodes
            .iter()
            .copied()
            .filter(|&n| {
                let node = self.node(n);
                node.alive
                    && node.kind != NodeKind::Module
                    && node.line().is_some_and(|l| l <= line)
                    && node.end_line.unwrap_or(node.line().unwrap_or(0)) >= line
            })
            .collect();
        v.sort_by_key(|&n| std::cmp::Reverse(self.node(n).line()));
        v
    }

    /// The alive children of `id` (direct), in node order.
    pub fn children(&self, id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes
            .iter()
            .enumerate()
            .filter_map(move |(i, n)| (n.alive && n.parent == Some(id)).then_some(NodeId(i as u32)))
    }

    /// The tags of `id` as `(key, value)` strings (key empty for non-literal tags).
    pub fn tags(&self, id: NodeId) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.node(id)
            .tags
            .iter()
            .map(|&(k, v)| (self.str(k), self.str(v)))
    }
}

/// Collects `*_test.exs` files below `dir`.
fn walk_tests(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else {
            continue;
        };
        let p = e.path();
        if ft.is_dir() {
            walk_tests(&p, out);
        } else if p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("_test.exs"))
        {
            out.push(p);
        }
    }
}

/// Reads `path` into `buf` (cleared by the caller) with one allocation at most.
fn read_into(path: &Path, buf: &mut Vec<u8>) -> std::io::Result<()> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata().map(|m| m.len() as usize).unwrap_or(0);
    buf.reserve(len + 1);
    f.read_to_end(buf)?;
    Ok(())
}
