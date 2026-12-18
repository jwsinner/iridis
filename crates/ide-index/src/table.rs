//! Workspace symbol table: interned names, one compact row per symbol, sorted for lookup.

use std::path::{Path, PathBuf};

use crate::extract::{AttrKind, DefKind, FileSymbols, ModuleKind, NONE, TestKind};
use crate::intern::{Interner, NameId};
use crate::span::Span;

mod cold;
pub(crate) use cold::ColdMerge;

/// Index of a file in a [`SymbolTable`].
///
/// Invariant: dense, assigned in insertion order; stable for the table's lifetime (removed
/// files keep their ID, marked not live).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileId(pub u32);

/// Per-file metadata.
#[derive(Clone, Debug)]
pub struct FileInfo {
    /// Absolute (or root-relative, as given) path.
    pub path: PathBuf,
    /// Source under `deps/` (dependency source), not the project's own.
    pub is_dependency: bool,
    /// File size in bytes at index time.
    pub bytes: u64,
    /// Syntax error nodes in the parse (the file was still indexed).
    pub error_nodes: u32,
    /// False once the file was removed; its rows are gone.
    pub live: bool,
}

/// What a [`Candidate`] row describes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum CandidateKind {
    /// `defmodule` (row's `name` is [`NameId::NONE`]).
    Module,
    /// `defprotocol`.
    Protocol,
    /// `defimpl` (module name is `Protocol.Target`).
    Impl,
    /// `def`.
    Function,
    /// `defp`.
    PrivateFunction,
    /// `defmacro`/`defguard`.
    Macro,
    /// `defmacrop`/`defguardp`.
    PrivateMacro,
    /// `defdelegate`.
    Delegate,
    /// `@type`/`@typep`/`@opaque`.
    Type,
    /// `@callback`/`@macrocallback`.
    Callback,
    /// ExUnit `describe`.
    Describe,
    /// ExUnit `test`.
    Test,
}

impl CandidateKind {
    /// True for module-level rows (module, protocol, impl).
    pub fn is_module(self) -> bool {
        matches!(
            self,
            CandidateKind::Module | CandidateKind::Protocol | CandidateKind::Impl
        )
    }
}

/// One symbol row: the quick-open candidate and lookup record (24 bytes).
///
/// Invariants: `module` is the full dotted module name (`Outer.Inner`, nesting resolved;
/// aliases inside the name are as written, not expanded); `name` is the function, type or test
/// name, or [`NameId::NONE`] for module rows; `line`/`col` locate the name (0-based, byte
/// column). Every row is *syntactic* ([`crate::Origin::Syntactic`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// Full module name.
    pub module: NameId,
    /// Member name, or [`NameId::NONE`] for a module row.
    pub name: NameId,
    /// Defining file.
    pub file: FileId,
    /// 0-based line of the name.
    pub line: u32,
    /// 0-based byte column of the name.
    pub col: u32,
    /// What the row is.
    pub kind: CandidateKind,
    /// Minimum arity (functions; `@type`/`@callback` arity; 0 otherwise).
    pub arity_min: u8,
    /// Maximum arity.
    pub arity_max: u8,
    /// From dependency source.
    pub is_dependency: bool,
}

/// Workspace-wide symbol table (ST-01 → LS-01 symbol search, B-04 quick-open, TE-01).
///
/// Invariants: after [`SymbolTable::finish`], `rows` is sorted by
/// (module name, module rows first, member name, arity), names compared as strings; lookups
/// require a finished table (they `debug_assert!` it). Adding or removing files un-finishes
/// it.
#[derive(Clone, Debug, Default)]
pub struct SymbolTable {
    names: Interner,
    files: Vec<FileInfo>,
    rows: Vec<Candidate>,
    /// `rank[id]` = position of name `id` in string order; valid when `sorted`.
    rank: Vec<u32>,
    sorted: bool,
    scratch_mods: Vec<NameId>,
    scratch_name: String,
}

fn utf8(src: &[u8], span: Span) -> &str {
    // Source is almost always UTF-8; a name slice that is not is skipped by callers.
    std::str::from_utf8(src.get(span.bytes()).unwrap_or(b"")).unwrap_or("")
}

impl SymbolTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// True if there are no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The interned names.
    pub fn names(&self) -> &Interner {
        &self.names
    }

    /// Text of a name ID (empty for [`NameId::NONE`]).
    pub fn name(&self, id: NameId) -> &str {
        if id.is_some() {
            self.names.resolve(id)
        } else {
            ""
        }
    }

    /// File metadata.
    pub fn file(&self, id: FileId) -> &FileInfo {
        &self.files[id.0 as usize]
    }

    /// All files ever added (check [`FileInfo::live`]).
    pub fn files(&self) -> &[FileInfo] {
        &self.files
    }

    /// All rows: the compact quick-open candidate list. Sorted once finished.
    pub fn candidates(&self) -> &[Candidate] {
        &self.rows
    }

    /// Adds a file's symbols. `src` must be the text `symbols` was extracted from.
    pub fn add_file(
        &mut self,
        path: PathBuf,
        is_dependency: bool,
        src: &[u8],
        symbols: &FileSymbols,
    ) -> FileId {
        let file = FileId(self.files.len() as u32);
        self.files.push(FileInfo {
            path,
            is_dependency,
            bytes: src.len() as u64,
            error_nodes: symbols.error_nodes,
            live: true,
        });
        self.add_rows(file, is_dependency, src, symbols);
        file
    }

    /// Adds rows for `file` without registering file metadata (workers of the cold index
    /// assign global file IDs up front).
    pub(crate) fn add_rows(
        &mut self,
        file: FileId,
        is_dependency: bool,
        src: &[u8],
        symbols: &FileSymbols,
    ) {
        self.sorted = false;

        // Full module names, parents first (FileSymbols invariant).
        self.scratch_mods.clear();
        for m in &symbols.modules {
            let written = utf8(src, m.name);
            self.scratch_name.clear();
            match m.kind {
                ModuleKind::Impl => {
                    self.scratch_name.push_str(written);
                    let target = match m.impl_for {
                        Some(f) => Some(utf8(src, f)),
                        None if m.parent != NONE => None,
                        None => Some(""),
                    };
                    match target {
                        Some(t) if !t.is_empty() => {
                            self.scratch_name.push('.');
                            self.scratch_name.push_str(t);
                        }
                        Some(_) => {}
                        None => {
                            let p = self.scratch_mods[m.parent as usize];
                            self.scratch_name.push('.');
                            self.scratch_name.push_str(self.names.resolve(p));
                        }
                    }
                }
                _ => {
                    if m.parent != NONE {
                        let p = self.scratch_mods[m.parent as usize];
                        self.scratch_name.push_str(self.names.resolve(p));
                        self.scratch_name.push('.');
                    }
                    self.scratch_name.push_str(written);
                }
            }
            let id = self.names.intern(&self.scratch_name);
            self.scratch_mods.push(id);
            self.rows.push(Candidate {
                module: id,
                name: NameId::NONE,
                file,
                line: m.name.start.line,
                col: m.name.start.col,
                kind: match m.kind {
                    ModuleKind::Module => CandidateKind::Module,
                    ModuleKind::Protocol => CandidateKind::Protocol,
                    ModuleKind::Impl => CandidateKind::Impl,
                },
                arity_min: 0,
                arity_max: 0,
                is_dependency,
            });
        }
        let module_of = |mods: &[NameId], m: u32| {
            if m == NONE {
                NameId::NONE
            } else {
                mods[m as usize]
            }
        };
        for f in &symbols.functions {
            let name = self.names.intern(utf8(src, f.name));
            self.rows.push(Candidate {
                module: module_of(&self.scratch_mods, f.module),
                name,
                file,
                line: f.name.start.line,
                col: f.name.start.col,
                kind: match f.kind {
                    DefKind::Def => CandidateKind::Function,
                    DefKind::Defp => CandidateKind::PrivateFunction,
                    DefKind::Defmacro | DefKind::Defguard => CandidateKind::Macro,
                    DefKind::Defmacrop | DefKind::Defguardp => CandidateKind::PrivateMacro,
                    DefKind::Defdelegate => CandidateKind::Delegate,
                },
                arity_min: f.arity_min,
                arity_max: f.arity_max,
                is_dependency,
            });
        }
        for a in &symbols.attributes {
            let kind = match a.kind {
                AttrKind::Spec => continue,
                AttrKind::Callback | AttrKind::Macrocallback => CandidateKind::Callback,
                AttrKind::Type | AttrKind::Typep | AttrKind::Opaque => CandidateKind::Type,
            };
            let name = self.names.intern(utf8(src, a.name));
            self.rows.push(Candidate {
                module: module_of(&self.scratch_mods, a.module),
                name,
                file,
                line: a.name.start.line,
                col: a.name.start.col,
                kind,
                arity_min: a.arity,
                arity_max: a.arity,
                is_dependency,
            });
        }
        for t in &symbols.tests {
            let name = self.names.intern(utf8(src, t.name));
            self.rows.push(Candidate {
                module: module_of(&self.scratch_mods, t.module),
                name,
                file,
                line: t.span.start.line,
                col: t.span.start.col,
                kind: match t.kind {
                    TestKind::Describe => CandidateKind::Describe,
                    TestKind::Test => CandidateKind::Test,
                },
                arity_min: 0,
                arity_max: 0,
                is_dependency,
            });
        }
    }

    /// Interns `name` (the dependency cache's loader, ADR 0260).
    pub(crate) fn intern_name(&mut self, name: &str) -> NameId {
        self.names.intern(name)
    }

    /// Appends one row whose file is registered elsewhere (the dependency cache's loader:
    /// rows decoded from a cache entry, ADR 0260). Un-finishes the table.
    pub(crate) fn push_row(&mut self, row: Candidate) {
        self.sorted = false;
        self.rows.push(row);
    }

    /// Removes a file's rows (for re-indexing a changed file: remove, add, finish).
    pub fn remove_file(&mut self, file: FileId) {
        self.files[file.0 as usize].live = false;
        self.rows.retain(|r| r.file != file);
    }

    /// Finds a live file by path (linear; for occasional updates, not hot paths).
    pub fn file_by_path(&self, path: &Path) -> Option<FileId> {
        self.files
            .iter()
            .position(|f| f.live && f.path == path)
            .map(|i| FileId(i as u32))
    }

    /// Appends every file and row of `other`; `other`'s file IDs are shifted past this
    /// table's files.
    pub fn merge(&mut self, other: SymbolTable) {
        let file_base = self.files.len() as u32;
        let mut other = other;
        self.files.append(&mut other.files);
        self.merge_impl(other, file_base);
    }

    fn merge_impl(&mut self, other: SymbolTable, file_base: u32) {
        let mut remap: Vec<NameId> = Vec::with_capacity(other.names.len());
        for (_, s) in other.names.iter() {
            remap.push(self.names.intern(s));
        }
        let map = |id: NameId| {
            if id.is_some() {
                remap[id.0 as usize]
            } else {
                NameId::NONE
            }
        };
        self.rows.reserve(other.rows.len());
        for r in other.rows {
            self.rows.push(Candidate {
                module: map(r.module),
                name: map(r.name),
                file: FileId(r.file.0 + file_base),
                ..r
            });
        }
        self.sorted = false;
    }

    /// Sorts rows for lookup and prefix iteration. Call after adding or removing files.
    pub fn finish(&mut self) {
        let n = self.names.len();
        let mut order: Vec<u32> = (0..n as u32).collect();
        let names = &self.names;
        order.sort_unstable_by(|&a, &b| names.resolve(NameId(a)).cmp(names.resolve(NameId(b))));
        self.rank.clear();
        self.rank.resize(n, 0);
        for (r, &id) in order.iter().enumerate() {
            // Rank 0 is reserved for NONE so module rows sort before their members.
            self.rank[id as usize] = r as u32 + 1;
        }
        let rank = &self.rank;
        let rk = |id: NameId| if id.is_some() { rank[id.0 as usize] } else { 0 };
        self.rows
            .sort_unstable_by_key(|r| (rk(r.module), rk(r.name), r.arity_max, r.file, r.line));
        self.sorted = true;
    }

    fn rk(&self, id: NameId) -> u32 {
        if id.is_some() {
            self.rank[id.0 as usize]
        } else {
            0
        }
    }

    /// Rows defining `module.function` with an arity range containing `arity`
    /// (`Module.function/arity` lookup). Empty if unknown.
    pub fn lookup(&self, module: &str, function: &str, arity: u8) -> &[Candidate] {
        let rows = self.members(module, function);
        // Rows for one (module, name) are few; the matching ones are contiguous by arity_max
        // except for overlapping default-argument ranges, which are rare: return the tight
        // contiguous run.
        let start = rows.partition_point(|r| r.arity_max < arity);
        let mut end = start;
        while end < rows.len() && rows[end].arity_min <= arity && arity <= rows[end].arity_max {
            end += 1;
        }
        if end == start {
            return &[];
        }
        &rows[start..end]
    }

    /// All rows named `module.function`, any arity, sorted by arity.
    pub fn members(&self, module: &str, function: &str) -> &[Candidate] {
        debug_assert!(self.sorted, "SymbolTable::finish() not called");
        let (Some(m), Some(f)) = (self.names.get(module), self.names.get(function)) else {
            return &[];
        };
        let key = (self.rk(m), self.rk(f));
        let lo = self
            .rows
            .partition_point(|r| (self.rk(r.module), self.rk(r.name)) < key);
        let hi =
            lo + self.rows[lo..].partition_point(|r| (self.rk(r.module), self.rk(r.name)) <= key);
        &self.rows[lo..hi]
    }

    /// The module's own rows and all its members (functions, types, tests), module rows first.
    pub fn module(&self, module: &str) -> &[Candidate] {
        debug_assert!(self.sorted, "SymbolTable::finish() not called");
        let Some(m) = self.names.get(module) else {
            return &[];
        };
        let k = self.rk(m);
        let lo = self.rows.partition_point(|r| self.rk(r.module) < k);
        let hi = lo + self.rows[lo..].partition_point(|r| self.rk(r.module) <= k);
        &self.rows[lo..hi]
    }

    /// Rows of every module whose full name starts with `prefix` (string order). Use for
    /// "jump to module" and as a pre-filter for quick-open.
    pub fn with_module_prefix(&self, prefix: &str) -> &[Candidate] {
        debug_assert!(self.sorted, "SymbolTable::finish() not called");
        let lo = self.rows.partition_point(|r| self.name(r.module) < prefix);
        let hi = lo + self.rows[lo..].partition_point(|r| self.name(r.module).starts_with(prefix));
        &self.rows[lo..hi]
    }

    /// Writes a display label (`Mod.fun/2`, `Mod.fun/1..3`, `Mod`, `Mod "test name"`) into
    /// `out` (cleared first).
    pub fn label_into(&self, c: &Candidate, out: &mut String) {
        out.clear();
        out.push_str(self.name(c.module));
        if c.kind.is_module() {
            return;
        }
        match c.kind {
            CandidateKind::Describe | CandidateKind::Test => {
                out.push_str(" \"");
                out.push_str(self.name(c.name));
                out.push('"');
            }
            _ => {
                if c.module.is_some() {
                    out.push('.');
                }
                out.push_str(self.name(c.name));
                out.push('/');
                push_u8(out, c.arity_min);
                if c.arity_max != c.arity_min {
                    out.push_str("..");
                    push_u8(out, c.arity_max);
                }
            }
        }
    }
}

fn push_u8(out: &mut String, v: u8) {
    if v >= 100 {
        out.push((b'0' + v / 100) as char);
    }
    if v >= 10 {
        out.push((b'0' + (v / 10) % 10) as char);
    }
    out.push((b'0' + v % 10) as char);
}
