//! The Application view's data (ADR 0420): one immutable [`BrowserModel`] per input
//! change, built off the UI thread, swapped in by pointer; [`flatten`] turns it into rows.
//!
//! Inputs: the workspace index's table (project files only; every module, function,
//! macro, guard and delegate with its arity range and line), the application model
//! (which app a file belongs to and whether it is a test file), per-file [`Details`]
//! (that file's parse, with clauses and heads, ADR 0421) and Expert's [`MacroFacts`]
//! (ADR 0423). A file with a detail is shown from it; every other file from the table.
//!
//! Every label is built here once (`SharedString`); the view clones pointers. Lower-case
//! copies of the names for filtering live in one string ([`BrowserModel::hay`]).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::SharedString;
use ide_index::{CandidateKind, NameId};
use ide_mix::project::{App, ProjectModel};

use super::macros::MacroFacts;
use crate::outline::adapter::{DefKind, FileOutline};
use crate::windex::Published;

/// Where an entry comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The workspace index or a file's parse (spec §3.2: labelled *syntactic*).
    Syntactic,
    /// Reported by Expert from compilation and absent from the source as parsed: made by a
    /// macro, or written in a way the syntactic index does not resolve.
    Macro,
}

/// How a file's facts were obtained (for keeping details current).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailSource {
    /// Parsed from disk; its length and modification time then.
    Disk(u64, Option<std::time::SystemTime>),
    /// The editor's parse of an open buffer (possibly unsaved).
    Buffer,
}

/// One file's parse.
#[derive(Clone, Debug)]
pub struct Detail {
    /// Modules, functions and clauses.
    pub outline: Arc<FileOutline>,
    /// Where it came from.
    pub source: DetailSource,
}

/// Per-file details by absolute path.
pub type Details = HashMap<PathBuf, Detail>;

/// Everything a build reads.
#[derive(Clone, Default)]
pub struct Inputs {
    /// The folder.
    pub root: PathBuf,
    /// The workspace index (`None`: nothing to show yet).
    pub index: Option<Arc<Published>>,
    /// The application model.
    pub project: Option<Arc<ProjectModel>>,
    /// Per-file details.
    pub details: Arc<Details>,
    /// Expert's definitions.
    pub macros: Option<Arc<MacroFacts>>,
}

/// A file entries point into.
pub struct FileRef {
    /// Absolute path.
    pub path: PathBuf,
    /// File name (shown next to modules).
    pub name: SharedString,
}

/// A top-level entry: an application, or "Other files".
pub struct Slot {
    /// App name.
    pub name: SharedString,
    /// Version, or directory relative to the root.
    pub detail: SharedString,
    /// The app's directory: the expansion key (`None`: "Other files").
    pub dir: Option<PathBuf>,
    /// What a provisional model guessed (tooltip).
    pub guessed: Option<SharedString>,
}

/// A module (or protocol, implementation).
pub struct Module {
    /// Full name.
    pub name: SharedString,
    /// Into [`BrowserModel::files`].
    pub file: u32,
    /// 0-based line.
    pub line: u32,
    /// Into [`BrowserModel::slots`].
    pub slot: u32,
    /// Under the app's test paths.
    pub is_test: bool,
    /// Its functions: `functions[fn_start..fn_end]`, in source order.
    pub fn_start: u32,
    /// End of its functions.
    pub fn_end: u32,
    /// Syntactic or from Expert.
    pub origin: Origin,
    /// Clauses are known (the file has a detail, or the module came from Expert).
    pub detailed: bool,
    /// Show the file name: it is not the one the name implies (`Foo.BarBaz` in
    /// `bar_baz.ex`, or `bar_baz_test.exs` for a test).
    pub file_hint: bool,
    /// Lower-case name: `hay[hay_start..hay_end]`.
    pub hay_start: u32,
    /// End of the lower-case name.
    pub hay_end: u32,
}

/// Whether `file` is the file name Elixir's convention gives module `name`: its last
/// segment in snake case with `.ex` or `.exs` (`Foo.HTTPClient` → `http_client.ex`,
/// `Foo.BarTest` → `bar_test.exs`).
fn conventional_file(name: &str, file: &str) -> bool {
    let last = name.rsplit('.').next().unwrap_or(name);
    let stem = file
        .strip_suffix(".exs")
        .or_else(|| file.strip_suffix(".ex"))
        .unwrap_or(file);
    let mut want = String::with_capacity(last.len() + 4);
    let chars: Vec<char> = last.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower =
                i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit());
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let prev_upper = i > 0 && chars[i - 1].is_ascii_uppercase();
            if prev_lower || (prev_upper && next_lower) {
                want.push('_');
            }
            want.push(c.to_ascii_lowercase());
        } else {
            want.push(c);
        }
    }
    stem == want
}

/// A function, macro, guard or delegate (all arities of one name with defaults).
pub struct Function {
    /// Into [`BrowserModel::modules`].
    pub module: u32,
    /// `name/arity` or `name/min..max`.
    pub label: SharedString,
    /// Kind of its first clause.
    pub kind: DefKind,
    /// 0-based line of its first clause.
    pub line: u32,
    /// Its clauses: `clauses[clause_start..clause_end]` (empty while unknown).
    pub clause_start: u32,
    /// End of its clauses.
    pub clause_end: u32,
    /// "2 clauses", or empty.
    pub count: SharedString,
    /// Syntactic or from Expert.
    pub origin: Origin,
    /// Lower-case label: `hay[hay_start..hay_end]`.
    pub hay_start: u32,
    /// End of the lower-case label.
    pub hay_end: u32,
}

impl Function {
    /// Number of clauses (0 while unknown).
    pub fn clause_count(&self) -> u32 {
        self.clause_end - self.clause_start
    }
}

/// A clause.
pub struct Clause {
    /// 0-based line.
    pub line: u32,
    /// Its head as written.
    pub head: SharedString,
}

/// What the view shows (see the module docs).
#[derive(Default)]
pub struct BrowserModel {
    /// Files.
    pub files: Vec<FileRef>,
    /// Apps, then "Other files" when needed.
    pub slots: Vec<Slot>,
    /// The model has apps: slot rows are shown.
    pub show_slots: bool,
    /// Sorted by (slot, is_test, name, file): each group is one contiguous range.
    pub modules: Vec<Module>,
    /// Grouped by module.
    pub functions: Vec<Function>,
    /// Grouped by function.
    pub clauses: Vec<Clause>,
    /// Lower-case names (see the entries' `hay_*`).
    pub hay: String,
    /// "N modules · M functions".
    pub summary: SharedString,
    /// Entries from Expert.
    pub macro_count: usize,
    /// The index generation it was built from (0: none).
    pub generation: u64,
    /// Build time, milliseconds.
    pub build_ms: f64,
}

/// The default expansion of a slot that has no saved state: a single app opens, an
/// umbrella's apps start collapsed.
pub fn slot_default(model: &BrowserModel, slot: u32) -> bool {
    let apps = model.slots.iter().filter(|s| s.dir.is_some()).count();
    slot == 0 && apps <= 1
}

struct PMod {
    name: SharedString,
    file: u32,
    line: u32,
    origin: Origin,
    detailed: bool,
}

struct PFn {
    module: u32,
    name: SharedString,
    arity_min: u8,
    arity_max: u8,
    kind: DefKind,
    line: u32,
    clause_start: u32,
    clause_end: u32,
    origin: Origin,
}

fn label_of(buf: &mut String, name: &str, min: u8, max: u8) -> SharedString {
    use std::fmt::Write as _;
    buf.clear();
    buf.push_str(name);
    if min < max {
        let _ = write!(buf, "/{min}..{max}");
    } else {
        let _ = write!(buf, "/{max}");
    }
    SharedString::from(buf.as_str())
}

fn kind_of(k: CandidateKind) -> Option<DefKind> {
    Some(match k {
        CandidateKind::Function => DefKind::Def,
        CandidateKind::PrivateFunction => DefKind::Defp,
        CandidateKind::Macro => DefKind::Defmacro,
        CandidateKind::PrivateMacro => DefKind::Defmacrop,
        CandidateKind::Delegate => DefKind::Defdelegate,
        _ => return None,
    })
}

struct Files {
    list: Vec<FileRef>,
    by_path: HashMap<PathBuf, u32>,
}

impl Files {
    fn get(&mut self, path: &Path) -> u32 {
        if let Some(i) = self.by_path.get(path) {
            return *i;
        }
        let i = self.list.len() as u32;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.list.push(FileRef {
            path: path.to_path_buf(),
            name: name.into(),
        });
        self.by_path.insert(path.to_path_buf(), i);
        i
    }
}

fn slot_of(a: &App, root: Option<&Path>) -> Slot {
    let mut guesses = Vec::new();
    if !a.name_declared {
        guesses.push("the name (from the folder)");
    }
    if !a.paths_exact {
        guesses.push("the source and test paths");
    }
    if !a.deps_exact {
        guesses.push("the dependencies");
    }
    let detail = match (&a.version, root.and_then(|r| a.dir.strip_prefix(r).ok())) {
        (Some(v), _) => SharedString::from(v.clone()),
        (None, Some(rel)) if !rel.as_os_str().is_empty() => {
            rel.to_string_lossy().replace('\\', "/").into()
        }
        _ => SharedString::new_static(""),
    };
    Slot {
        name: a.name.clone().into(),
        detail,
        dir: Some(a.dir.clone()),
        guessed: (!guesses.is_empty()).then(|| {
            format!(
                "Read from files without running mix.exs; guessed: {}.",
                guesses.join(", ")
            )
            .into()
        }),
    }
}

/// Without an application model: test files by path convention.
fn is_test_path(rel: &str) -> bool {
    rel.starts_with("test/") || rel.contains("/test/") || rel.ends_with("_test.exs")
}

/// Builds the model (blocking; call off the UI thread).
pub fn build(inp: &Inputs) -> BrowserModel {
    let t0 = std::time::Instant::now();
    let Some(index) = inp.index.as_deref() else {
        return BrowserModel::default();
    };
    let table = &index.table;
    let mut files = Files {
        list: Vec::new(),
        by_path: HashMap::new(),
    };
    let mut mods: Vec<PMod> = Vec::new();
    let mut fns: Vec<PFn> = Vec::new();
    let mut clauses: Vec<Clause> = Vec::new();
    let mut buf = String::new();

    // Files with a detail: their parse, clauses included.
    let mut covered: HashSet<u32> = HashSet::new();
    let mut detail_paths: Vec<&PathBuf> = inp
        .details
        .keys()
        .filter(|p| p.starts_with(&inp.root))
        .collect();
    detail_paths.sort();
    for path in detail_paths {
        let d = &inp.details[path];
        let file = files.get(path);
        covered.insert(file);
        for m in &d.outline.modules {
            let mi = mods.len() as u32;
            mods.push(PMod {
                name: m.name.as_str().into(),
                file,
                line: m.line,
                origin: Origin::Syntactic,
                detailed: true,
            });
            for f in &m.functions {
                let cs = clauses.len() as u32;
                clauses.extend(f.clauses.iter().map(|c| Clause {
                    line: c.line,
                    head: c.head.as_str().into(),
                }));
                fns.push(PFn {
                    module: mi,
                    name: f.name.as_str().into(),
                    arity_min: f.arity_min.min(255) as u8,
                    arity_max: f.arity.min(255) as u8,
                    kind: f.kind,
                    line: f.clauses.first().map_or(m.line, |c| c.line),
                    clause_start: cs,
                    clause_end: clauses.len() as u32,
                    origin: Origin::Syntactic,
                });
            }
        }
    }

    // Every other project file: from the table. Rows are sorted by module name with the
    // module rows first, so a member's module row (same name, same file) came before it.
    let mut file_of: Vec<u32> = vec![u32::MAX; table.files().len()];
    for (i, f) in table.files().iter().enumerate() {
        if f.live && !f.is_dependency {
            let id = files.get(&f.path);
            if !covered.contains(&id) {
                file_of[i] = id;
            }
        }
    }
    let mut mod_of: HashMap<(NameId, u32), u32> = HashMap::new();
    let mut names: HashMap<NameId, SharedString> = HashMap::new();
    for c in table.candidates() {
        if c.is_dependency {
            continue;
        }
        let file = file_of[c.file.0 as usize];
        if file == u32::MAX {
            continue;
        }
        if c.kind.is_module() {
            let name = names
                .entry(c.module)
                .or_insert_with(|| table.name(c.module).into())
                .clone();
            mod_of.entry((c.module, file)).or_insert_with(|| {
                mods.push(PMod {
                    name,
                    file,
                    line: c.line,
                    origin: Origin::Syntactic,
                    detailed: false,
                });
                mods.len() as u32 - 1
            });
            continue;
        }
        let Some(kind) = kind_of(c.kind) else {
            continue;
        };
        let Some(&module) = mod_of.get(&(c.module, file)) else {
            continue;
        };
        fns.push(PFn {
            module,
            name: table.name(c.name).into(),
            arity_min: c.arity_min,
            arity_max: c.arity_max,
            kind,
            line: c.line,
            clause_start: 0,
            clause_end: 0,
            origin: Origin::Syntactic,
        });
    }

    // Expert's definitions the source does not show (ADR 0423).
    let mut macro_count = 0;
    if let Some(mf) = inp.macros.as_deref() {
        let mut by_name: HashMap<SharedString, u32> = HashMap::new();
        for (i, m) in mods.iter().enumerate() {
            by_name.entry(m.name.clone()).or_insert(i as u32);
        }
        // (module name, function name) → arity ranges, over every entry of that module.
        let mut known: HashMap<(SharedString, SharedString), Vec<(u8, u8)>> = HashMap::new();
        for f in &fns {
            known
                .entry((mods[f.module as usize].name.clone(), f.name.clone()))
                .or_default()
                .push((f.arity_min, f.arity_max));
        }
        let mut add_module = |name: &str, path: &Path, line: u32, mods: &mut Vec<PMod>| {
            let key = SharedString::from(name.to_owned());
            if let Some(i) = by_name.get(&key) {
                return (*i, false);
            }
            let file = files.get(path);
            let i = mods.len() as u32;
            mods.push(PMod {
                name: key.clone(),
                file,
                line,
                origin: Origin::Macro,
                detailed: true,
            });
            by_name.insert(key, i);
            (i, true)
        };
        for m in &mf.modules {
            if add_module(&m.name, &m.path, m.line, &mut mods).1 {
                macro_count += 1;
            }
        }
        let mut seen: HashSet<(&str, &str, u8)> = HashSet::new();
        for f in &mf.functions {
            if !seen.insert((&f.module, &f.name, f.arity)) {
                continue;
            }
            let key = (
                SharedString::from(f.module.clone()),
                SharedString::from(f.name.clone()),
            );
            if known
                .get(&key)
                .is_some_and(|v| v.iter().any(|(a, b)| (*a..=*b).contains(&f.arity)))
            {
                continue;
            }
            let (module, made) = add_module(&f.module, &f.path, f.line, &mut mods);
            if made {
                macro_count += 1;
            }
            macro_count += 1;
            fns.push(PFn {
                module,
                name: key.1,
                arity_min: f.arity,
                arity_max: f.arity,
                kind: DefKind::Def,
                line: f.line,
                clause_start: 0,
                clause_end: 0,
                origin: Origin::Macro,
            });
        }
    }

    // Slots and each file's (slot, is_test).
    let model = inp.project.as_deref();
    let apps: &[App] = model.map_or(&[], |m| &m.apps);
    let root = model.map(|m| m.root.as_path());
    let mut slots: Vec<Slot> = apps.iter().map(|a| slot_of(a, root)).collect();
    let other = slots.len() as u32;
    let mut other_used = false;
    let place: Vec<(u32, bool)> = files
        .list
        .iter()
        .map(|f| {
            let rel = f
                .path
                .strip_prefix(&inp.root)
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            let app = model
                .and_then(|m| m.app_for(&f.path))
                .and_then(|a| apps.iter().position(|b| b.dir == a.dir));
            match app {
                Some(i) => {
                    let a = &apps[i];
                    let test =
                        a.test_dirs().any(|d| f.path.starts_with(d)) || rel.ends_with("_test.exs");
                    (i as u32, test)
                }
                None => (other, is_test_path(&rel)),
            }
        })
        .collect();
    for m in &mods {
        other_used |= place[m.file as usize].0 == other;
    }
    if other_used || slots.is_empty() {
        slots.push(Slot {
            name: SharedString::new_static("Other files"),
            detail: SharedString::new_static(""),
            dir: None,
            guessed: None,
        });
    }

    // Order modules, then lay out their functions contiguously in source order.
    let mut order: Vec<u32> = (0..mods.len() as u32).collect();
    order.sort_by(|&a, &b| {
        let (ma, mb) = (&mods[a as usize], &mods[b as usize]);
        let (pa, pb) = (place[ma.file as usize], place[mb.file as usize]);
        (
            pa.0,
            pa.1,
            &ma.name,
            &files.list[ma.file as usize].path,
            ma.line,
        )
            .cmp(&(
                pb.0,
                pb.1,
                &mb.name,
                &files.list[mb.file as usize].path,
                mb.line,
            ))
    });
    let mut new_pos = vec![0u32; mods.len()];
    for (pos, &old) in order.iter().enumerate() {
        new_pos[old as usize] = pos as u32;
    }
    // Source order; several made at one line (a macro call) by name.
    fns.sort_by(|a, b| {
        (new_pos[a.module as usize], a.line, &a.name, a.arity_min).cmp(&(
            new_pos[b.module as usize],
            b.line,
            &b.name,
            b.arity_min,
        ))
    });
    let mut hay = String::new();
    let push_hay = |hay: &mut String, s: &str| {
        let start = hay.len() as u32;
        for ch in s.chars() {
            hay.extend(ch.to_lowercase());
        }
        (start, hay.len() as u32)
    };
    let mut out_fns: Vec<Function> = Vec::with_capacity(fns.len());
    let mut out_mods: Vec<Module> = Vec::with_capacity(mods.len());
    let mut fi = 0;
    let mut function_count = 0;
    for (pos, &old) in order.iter().enumerate() {
        let m = &mods[old as usize];
        let (hs, he) = push_hay(&mut hay, &m.name);
        let fn_start = out_fns.len() as u32;
        while fi < fns.len() && new_pos[fns[fi].module as usize] == pos as u32 {
            let f = &fns[fi];
            let label = label_of(&mut buf, &f.name, f.arity_min, f.arity_max);
            let (fhs, fhe) = push_hay(&mut hay, &label);
            let n = f.clause_end - f.clause_start;
            out_fns.push(Function {
                module: pos as u32,
                label,
                kind: f.kind,
                line: f.line,
                clause_start: f.clause_start,
                clause_end: f.clause_end,
                count: if n > 1 {
                    format!("{n} clauses").into()
                } else {
                    SharedString::new_static("")
                },
                origin: f.origin,
                hay_start: fhs,
                hay_end: fhe,
            });
            function_count += 1;
            fi += 1;
        }
        let (slot, is_test) = place[m.file as usize];
        out_mods.push(Module {
            name: m.name.clone(),
            file: m.file,
            line: m.line,
            slot,
            is_test,
            fn_start,
            fn_end: out_fns.len() as u32,
            origin: m.origin,
            detailed: m.detailed,
            // A macro-made module's file is the macro call's: the tag says enough.
            file_hint: m.origin == Origin::Syntactic
                && !conventional_file(&m.name, &files.list[m.file as usize].name),
            hay_start: hs,
            hay_end: he,
        });
    }
    let summary = if macro_count > 0 {
        format!(
            "{} modules · {function_count} functions · {macro_count} from Expert",
            out_mods.len()
        )
    } else {
        format!("{} modules · {function_count} functions", out_mods.len())
    };
    BrowserModel {
        files: files.list,
        show_slots: !apps.is_empty(),
        slots,
        modules: out_mods,
        functions: out_fns,
        clauses,
        hay,
        summary: summary.into(),
        macro_count,
        generation: index.generation,
        build_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

/// A visible row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// An app (or "Other files").
    Slot(u32),
    /// Modules (`false`) or Tests (`true`) of a slot.
    Group(u32, bool),
    /// A module.
    Module(u32),
    /// A function (global index).
    Function(u32),
    /// A clause: (function, clause global index).
    Clause(u32, u32),
}

/// The user's expansion state, kept across model swaps (keys are names and directories,
/// not indices).
#[derive(Default)]
pub struct Expansion {
    /// Slot dir → (expanded, [Modules, Tests] expanded).
    pub slots: HashMap<Option<PathBuf>, (bool, [bool; 2])>,
    /// Expanded modules, by name.
    pub modules: HashSet<SharedString>,
    /// Expanded functions: (module name, label).
    pub functions: HashSet<(SharedString, SharedString)>,
}

impl Expansion {
    /// (expanded, groups) of slot `si`, defaults applied.
    pub fn slot(&self, model: &BrowserModel, si: u32) -> (bool, [bool; 2]) {
        let s = &model.slots[si as usize];
        self.slots
            .get(&s.dir)
            .copied()
            .unwrap_or_else(|| (s.dir.is_none() || slot_default(model, si), [true, false]))
    }
}

/// A lower-case filter, split for `Module.fun` queries.
#[derive(Clone, Debug, Default)]
pub struct Filter {
    /// The whole query, lower-case (empty: no filter).
    pub all: String,
    /// For a query with a `.`: the part before the last `.` (matched against module
    /// names) and after it (against function labels).
    pub split: Option<(String, String)>,
}

impl Filter {
    /// From the text the user typed.
    pub fn new(text: &str) -> Filter {
        let all = text.trim().to_lowercase();
        let split = all
            .rsplit_once('.')
            .filter(|(m, _)| !m.is_empty())
            .map(|(m, f)| (m.to_owned(), f.to_owned()));
        Filter { all, split }
    }

    /// No filter.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

fn hay(model: &BrowserModel, start: u32, end: u32) -> &str {
    &model.hay[start as usize..end as usize]
}

/// Does the module's name match?
fn module_matches(model: &BrowserModel, m: &Module, q: &Filter) -> bool {
    hay(model, m.hay_start, m.hay_end).contains(q.all.as_str())
}

/// Does the function match (by its label, or `Module.fun` as a whole)?
fn function_matches(model: &BrowserModel, m: &Module, f: &Function, q: &Filter) -> bool {
    let label = hay(model, f.hay_start, f.hay_end);
    if label.contains(q.all.as_str()) {
        return true;
    }
    match &q.split {
        Some((mq, fq)) => {
            hay(model, m.hay_start, m.hay_end).contains(mq.as_str()) && label.contains(fq.as_str())
        }
        None => false,
    }
}

/// The visible rows for `model` with expansion `ex` and filter `q` (cleared and refilled
/// into `rows`). With a filter, slots and groups with matches are open, modules matched
/// through a function show only their matching functions, and modules matched by name
/// follow their expansion.
pub fn flatten(model: &BrowserModel, ex: &Expansion, q: &Filter, rows: &mut Vec<Row>) {
    rows.clear();
    let filtering = !q.is_empty();
    let mut at = 0usize;
    let mods = &model.modules;
    for si in 0..model.slots.len() as u32 {
        let end = at + mods[at..].partition_point(|m| m.slot == si);
        let (open, groups) = ex.slot(model, si);
        let split = at + mods[at..end].partition_point(|m| !m.is_test);
        // Which modules show, and whether through their functions.
        let mut any = false;
        let mut group_any = [false, false];
        if filtering {
            for (mi, m) in mods.iter().enumerate().take(end).skip(at) {
                if module_visible(model, mi, q).is_some() {
                    any = true;
                    group_any[m.is_test as usize] = true;
                }
            }
            if !any {
                at = end;
                continue;
            }
        } else if model.slots[si as usize].dir.is_none() && at == end {
            continue; // "Other files" with nothing in it
        }
        if model.show_slots {
            rows.push(Row::Slot(si));
            if !open && !filtering {
                at = end;
                continue;
            }
        }
        for (is_test, range) in [(false, at..split), (true, split..end)] {
            if range.is_empty() || (filtering && !group_any[is_test as usize]) {
                continue;
            }
            rows.push(Row::Group(si, is_test));
            if !groups[is_test as usize] && !filtering {
                continue;
            }
            for mi in range {
                let m = &mods[mi];
                let through = if filtering {
                    match module_visible(model, mi, q) {
                        Some(t) => t,
                        None => continue,
                    }
                } else {
                    false
                };
                rows.push(Row::Module(mi as u32));
                let expanded = ex.modules.contains(&m.name);
                if !expanded && !through {
                    continue;
                }
                for fi in m.fn_start..m.fn_end {
                    let f = &model.functions[fi as usize];
                    if through && !expanded && !function_matches(model, m, f, q) {
                        continue;
                    }
                    rows.push(Row::Function(fi));
                    if f.clause_count() > 1
                        && ex.functions.contains(&(m.name.clone(), f.label.clone()))
                    {
                        for ci in f.clause_start..f.clause_end {
                            rows.push(Row::Clause(fi, ci));
                        }
                    }
                }
            }
        }
        at = end;
    }
}

/// With a filter: `None` if module `mi` is hidden, `Some(true)` if it shows through a
/// matching function (and only those show), `Some(false)` if its name matches.
fn module_visible(model: &BrowserModel, mi: usize, q: &Filter) -> Option<bool> {
    let m = &model.modules[mi];
    if module_matches(model, m, q) {
        return Some(false);
    }
    model.functions[m.fn_start as usize..m.fn_end as usize]
        .iter()
        .any(|f| function_matches(model, m, f, q))
        .then_some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_browser::macros::{ExpertFunction, ExpertModule};
    use crate::outline::adapter::OutlineSource as _;

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\proj")
        } else {
            PathBuf::from("/proj")
        }
    }

    /// A table built from sources, as the index worker would.
    fn index(files: &[(&str, &str)]) -> Arc<Published> {
        let mut t = ide_index::SymbolTable::new();
        let mut ix = ide_index::FileIndexer::new();
        for (rel, src) in files {
            let syms = ix.index(src.as_bytes()).clone();
            t.add_file(
                root().join(rel),
                rel.starts_with("deps/"),
                src.as_bytes(),
                &syms,
            );
        }
        t.finish();
        Arc::new(crate::windex::Published::for_tests(root(), t))
    }

    const A: &str = "defmodule App.A do\n  def run(x), do: x\n  def run(x, y), do: x + y\n  defp helper(0), do: 0\n  defp helper(n), do: n\n  defmacro m(a), do: a\nend\n";
    const B: &str = "defmodule App.B do\n  defmodule Inner do\n    def deep, do: :ok\n  end\n  def with_default(a, b \\\\ 1), do: a + b\nend\n";
    const T: &str =
        "defmodule App.ATest do\n  use ExUnit.Case\n  test \"x\" do\n    assert true\n  end\nend\n";
    const DEP: &str = "defmodule Dep do\n  def f, do: 1\nend\n";

    fn inputs() -> Inputs {
        Inputs {
            root: root(),
            index: Some(index(&[
                ("lib/a.ex", A),
                ("lib/b.ex", B),
                ("test/a_test.exs", T),
                ("deps/dep/lib/dep.ex", DEP),
            ])),
            ..Inputs::default()
        }
    }

    fn labels(m: &BrowserModel, rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match *r {
                Row::Slot(s) => format!("slot {}", m.slots[s as usize].name),
                Row::Group(_, t) => (if t { "Tests" } else { "Modules" }).to_owned(),
                Row::Module(i) => format!("mod {}", m.modules[i as usize].name),
                Row::Function(f) => format!("fn {}", m.functions[f as usize].label),
                Row::Clause(_, c) => format!("clause {}", m.clauses[c as usize].head),
            })
            .collect()
    }

    #[test]
    fn modules_and_functions_from_the_index_without_deps() {
        let m = build(&inputs());
        let names: Vec<&str> = m.modules.iter().map(|m| m.name.as_ref()).collect();
        assert_eq!(names, ["App.A", "App.B", "App.B.Inner", "App.ATest"]);
        assert!(m.modules[3].is_test);
        let a = &m.modules[0];
        let fns: Vec<&str> = m.functions[a.fn_start as usize..a.fn_end as usize]
            .iter()
            .map(|f| f.label.as_ref())
            .collect();
        // One row per name and arity range, in source order; clauses not known yet.
        assert_eq!(fns, ["run/1", "run/2", "helper/1", "m/1"]);
        assert!(!a.detailed);
        let b = &m.modules[1];
        assert_eq!(
            m.functions[b.fn_start as usize].label.as_ref(),
            "with_default/1..2"
        );
        assert_eq!(m.summary.as_ref(), "4 modules · 6 functions");
        assert!(!m.show_slots, "no application model: no app rows");
    }

    #[test]
    fn a_detail_adds_clauses_and_heads() {
        let mut inp = inputs();
        let outline = crate::outline::adapter::IndexSource.outline(Path::new("a.ex"), A);
        let mut d = Details::new();
        d.insert(
            root().join("lib/a.ex"),
            Detail {
                outline: Arc::new(outline),
                source: DetailSource::Buffer,
            },
        );
        inp.details = Arc::new(d);
        let m = build(&inp);
        let a = &m.modules[0];
        assert!(a.detailed);
        let helper = &m.functions[a.fn_start as usize + 2];
        assert_eq!(helper.label.as_ref(), "helper/1");
        assert_eq!(helper.count.as_ref(), "2 clauses");
        let mut ex = Expansion::default();
        ex.modules.insert(a.name.clone());
        ex.functions.insert((a.name.clone(), helper.label.clone()));
        let mut rows = Vec::new();
        flatten(&m, &ex, &Filter::default(), &mut rows);
        let l = labels(&m, &rows);
        assert_eq!(
            l[..8],
            [
                "Modules",
                "mod App.A",
                "fn run/1",
                "fn run/2",
                "fn helper/1",
                "clause defp helper(0), do: 0",
                "clause defp helper(n), do: n",
                "fn m/1",
            ]
        );
    }

    #[test]
    fn filter_shows_matches_with_their_parents() {
        let m = build(&inputs());
        let mut rows = Vec::new();
        flatten(&m, &Expansion::default(), &Filter::new("help"), &mut rows);
        assert_eq!(labels(&m, &rows), ["Modules", "mod App.A", "fn helper/1"]);
        flatten(&m, &Expansion::default(), &Filter::new("inner"), &mut rows);
        assert_eq!(labels(&m, &rows), ["Modules", "mod App.B.Inner"]);
        flatten(&m, &Expansion::default(), &Filter::new("b.with"), &mut rows);
        assert_eq!(
            labels(&m, &rows),
            ["Modules", "mod App.B", "fn with_default/1..2"]
        );
        flatten(&m, &Expansion::default(), &Filter::new("atest"), &mut rows);
        assert_eq!(labels(&m, &rows), ["Tests", "mod App.ATest"]);
        flatten(&m, &Expansion::default(), &Filter::new("zzz"), &mut rows);
        assert!(rows.is_empty());
        // Unfiltered and collapsed: groups and modules only (Tests collapsed).
        flatten(&m, &Expansion::default(), &Filter::default(), &mut rows);
        assert_eq!(
            labels(&m, &rows),
            [
                "Modules",
                "mod App.A",
                "mod App.B",
                "mod App.B.Inner",
                "Tests"
            ]
        );
    }

    #[test]
    fn expert_entries_missing_from_the_source_are_labelled() {
        let mut inp = inputs();
        let p = root().join("lib/a.ex");
        let f = |module: &str, name: &str, arity: u8| ExpertFunction {
            module: module.into(),
            name: name.into(),
            arity,
            path: p.clone(),
            line: 3,
        };
        inp.macros = Some(Arc::new(MacroFacts {
            modules: vec![
                ExpertModule {
                    name: "App.A".into(),
                    path: p.clone(),
                    line: 0,
                },
                ExpertModule {
                    name: "App.Made".into(),
                    path: p.clone(),
                    line: 2,
                },
            ],
            functions: vec![
                f("App.A", "run", 1),          // in the source
                f("App.B", "with_default", 2), // in the source (default argument)
                f("App.A", "generated", 0),    // made by a macro
                f("App.A", "generated", 0),    // reported twice
                f("App.Made", "hello", 1),
            ],
        }));
        let m = build(&inp);
        let a = m
            .modules
            .iter()
            .find(|x| x.name.as_ref() == "App.A")
            .unwrap();
        let made: Vec<(&str, Origin)> = m.functions[a.fn_start as usize..a.fn_end as usize]
            .iter()
            .map(|f| (f.label.as_ref(), f.origin))
            .collect();
        assert!(made.contains(&("generated/0", Origin::Macro)), "{made:?}");
        assert!(made.contains(&("run/1", Origin::Syntactic)));
        assert_eq!(made.len(), 5);
        let mm = m
            .modules
            .iter()
            .find(|x| x.name.as_ref() == "App.Made")
            .unwrap();
        assert_eq!(mm.origin, Origin::Macro);
        assert_eq!(mm.fn_end - mm.fn_start, 1);
        assert_eq!(m.macro_count, 3);
        assert!(m.summary.ends_with("3 from Expert"), "{}", m.summary);
    }

    #[test]
    fn apps_group_modules_and_an_umbrella_starts_collapsed() {
        let mut inp = Inputs {
            root: root(),
            index: Some(index(&[
                (
                    "apps/one/lib/one.ex",
                    "defmodule One do\n  def a, do: 1\nend\n",
                ),
                (
                    "apps/two/lib/two.ex",
                    "defmodule Two do\n  def b, do: 2\nend\n",
                ),
                ("apps/two/test/two_test.exs", "defmodule TwoTest do\nend\n"),
                ("rel/tool.exs", "defmodule Tool do\nend\n"),
            ])),
            ..Inputs::default()
        };
        let app = |name: &str| App {
            name: name.into(),
            name_declared: true,
            dir: root().join("apps").join(name),
            version: None,
            source_paths: vec!["lib".into()],
            erlang_paths: Vec::new(),
            test_paths: vec!["test".into()],
            paths_exact: true,
            deps: Vec::new(),
            deps_exact: true,
        };
        inp.project = Some(Arc::new(ProjectModel {
            root: root(),
            origin: ide_mix::project::Origin::Probed,
            umbrella: true,
            apps_path: Some("apps".into()),
            apps: vec![app("one"), app("two")],
            probe: None,
        }));
        let m = build(&inp);
        assert!(m.show_slots);
        let slots: Vec<&str> = m.slots.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(slots, ["one", "two", "Other files"]);
        let mut rows = Vec::new();
        flatten(&m, &Expansion::default(), &Filter::default(), &mut rows);
        assert_eq!(
            labels(&m, &rows),
            [
                "slot one",
                "slot two",
                "slot Other files",
                "Modules",
                "mod Tool"
            ]
        );
        let mut ex = Expansion::default();
        ex.slots
            .insert(Some(root().join("apps/two")), (true, [true, true]));
        flatten(&m, &ex, &Filter::default(), &mut rows);
        assert_eq!(
            labels(&m, &rows)[1..5],
            ["slot two", "Modules", "mod Two", "Tests"]
        );
        assert_eq!(labels(&m, &rows)[5], "mod TwoTest");
    }

    #[test]
    fn file_names_shown_only_when_not_implied() {
        assert!(conventional_file("SampleBank.Account", "account.ex"));
        assert!(conventional_file(
            "SampleBank.AccountSupervisor",
            "account_supervisor.ex"
        ));
        assert!(conventional_file("App.AccountTest", "account_test.exs"));
        assert!(conventional_file("Foo.HTTPClient", "http_client.ex"));
        assert!(conventional_file("Foo.V2Api", "v2_api.ex"));
        assert!(!conventional_file(
            "SampleBank.Formattable.Atom",
            "formattable.ex"
        ));
        assert!(!conventional_file("SampleBank.MixProject", "mix.exs"));
    }

    /// Every committed fixture (C-03 acceptance): the index gives modules and functions,
    /// and once each file is parsed (as a first expand does) every function has clauses.
    #[test]
    fn every_committed_fixture_gives_the_full_tree() {
        let fx = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
        let names = [
            "library",
            "phoenix",
            "otp",
            "umbrella",
            "distributed",
            "packages",
            "parse",
        ];
        for name in names {
            let root = fx.join(name);
            let ix = ide_index::index_workspace(&root, &ide_index::IndexOptions::default())
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let mut inp = Inputs {
                root: root.clone(),
                index: Some(Arc::new(crate::windex::Published::for_tests(
                    root.clone(),
                    ix.table,
                ))),
                project: Some(Arc::new(ide_mix::project::files::detect(&root))),
                details: Arc::default(),
                macros: None,
            };
            let m = build(&inp);
            assert!(!m.modules.is_empty(), "{name}: no modules");
            assert!(!m.functions.is_empty(), "{name}: no functions");
            let mut details = Details::default();
            for f in &m.files {
                let text = std::fs::read_to_string(&f.path).unwrap();
                let outline = crate::outline::adapter::IndexSource.outline(&f.path, &text);
                details.insert(
                    f.path.clone(),
                    Detail {
                        outline: Arc::new(outline),
                        source: DetailSource::Buffer,
                    },
                );
            }
            inp.details = Arc::new(details);
            let full = build(&inp);
            assert!(
                full.modules.len() >= m.modules.len(),
                "{name}: modules lost"
            );
            for f in &full.functions {
                assert!(
                    f.clause_end > f.clause_start,
                    "{name}: {} has no clause",
                    f.label
                );
            }
            // Everything expanded: slot → module → function → clause rows all present.
            let mut ex = Expansion::default();
            for md in &full.modules {
                ex.modules.insert(md.name.clone());
                for f in &full.functions[md.fn_start as usize..md.fn_end as usize] {
                    ex.functions.insert((md.name.clone(), f.label.clone()));
                }
            }
            for sl in &full.slots {
                ex.slots.insert(sl.dir.clone(), (true, [true, true]));
            }
            let mut rows = Vec::new();
            flatten(&full, &ex, &Filter::default(), &mut rows);
            let has = |p: fn(&Row) -> bool| rows.iter().any(p);
            assert!(
                has(|r| matches!(r, Row::Module(_))),
                "{name}: no module rows"
            );
            assert!(
                has(|r| matches!(r, Row::Function(_))),
                "{name}: no function rows"
            );
            // A one-clause function has no clause rows (its row is the clause).
            let multi = full.functions.iter().any(|f| f.clause_count() > 1);
            assert_eq!(
                has(|r| matches!(r, Row::Clause(..))),
                multi,
                "{name}: clause rows"
            );
        }
    }
}
