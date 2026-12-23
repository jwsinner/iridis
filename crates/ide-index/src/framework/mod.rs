//! Framework facts (C-23; ADRs 0890–0897): what Phoenix and Ecto define with macros, which a
//! generic index does not see.
//!
//! This is the first framework adapter (ADR 0710) and is shaped so FW-01 can generalise it:
//!
//! - **Activation** ([`Adapters`]): each rule set turns on when its package is in
//!   `mix.lock` (or `mix.exs` before the first `deps.get`). With none active, a build reads
//!   two small files and returns.
//! - **Rules over the parsed tree**: routers ([`Router`]), endpoints, schemas
//!   ([`Schema`]), migrations ([`Migration`]), function components with `attr`/`slot`
//!   ([`Component`]) and what `use`/`quote` inject ([`ModuleFacts`]). They run on the files a
//!   byte prefilter picks (a few per project), not on the cold index's path, so the index
//!   budgets do not move.
//! - **Text rules**: verified routes (`~p`) by a byte scan of every project source, HEEx
//!   templates included ([`verified`]).
//! - **Queries** ([`FrameworkFacts`]): routes, the component a HEEx tag calls, the route a
//!   `~p` means and the uses of a route, schemas and the migrations that touch their
//!   tables.
//!
//! A build is incremental: files whose size and modification time are unchanged keep their
//! facts from the previous build ([`FrameworkFacts::build`] takes it).

mod ecto;
pub mod heex;
mod module;
mod router;
mod syntax;
pub mod verified;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use memchr::memmem;
use tree_sitter::{Node, Parser};

pub use ecto::{Assoc, AssocKind, Embed, Field, Migration, Schema, TableOp, migration_file_name};
pub use heex::{AttrUse, Context, Problem, Tag, TagName};
pub use module::{Attr, Component, Injects, ModuleFacts, Slot};
pub use router::{Endpoint, Route, RouteKind, Router};
pub use syntax::{Aliases, last_segment, underscore};
pub use verified::VerifiedUse;

use crate::span::Pos;

/// Which framework rule sets are on for a project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Adapters {
    /// `phoenix`: routers, endpoints, verified routes.
    pub phoenix: bool,
    /// `phoenix_live_view`: function components and HEEx calls.
    pub live_view: bool,
    /// `ecto`: schemas.
    pub ecto: bool,
    /// `ecto_sql`: migrations (and the migration commands).
    pub ecto_sql: bool,
}

impl Adapters {
    /// True if any rule set is on.
    pub fn any(self) -> bool {
        self.phoenix || self.live_view || self.ecto || self.ecto_sql
    }

    /// Reads activation from a project's `mix.lock`, or its `mix.exs` deps when there is
    /// no lock yet.
    pub fn detect(root: &Path) -> Self {
        let lock = std::fs::read(root.join("mix.lock")).unwrap_or_default();
        if !lock.is_empty() {
            let has = |p: &[u8]| memmem::find(&lock, p).is_some();
            return Adapters {
                phoenix: has(b"\"phoenix\":"),
                live_view: has(b"\"phoenix_live_view\":"),
                ecto: has(b"\"ecto\":"),
                ecto_sql: has(b"\"ecto_sql\":"),
            };
        }
        let mix = std::fs::read(root.join("mix.exs")).unwrap_or_default();
        let has = |p: &[u8]| memmem::find(&mix, p).is_some();
        Adapters {
            phoenix: has(b"{:phoenix,"),
            live_view: has(b"{:phoenix_live_view,"),
            ecto: has(b"{:ecto,") || has(b"{:ecto_sql,"),
            ecto_sql: has(b"{:ecto_sql,"),
        }
    }
}

/// One source file's facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileFacts {
    /// Absolute path.
    pub path: PathBuf,
    /// Under `deps/`.
    pub is_dependency: bool,
    /// (size, modification time in ns) when read.
    pub stamp: (u64, u64),
    /// Parsed (the prefilter matched).
    pub parsed: bool,
    /// Modules defined in the file (nested ones too).
    pub modules: Vec<ModuleFacts>,
    /// Router modules.
    pub routers: Vec<Router>,
    /// Endpoint modules.
    pub endpoints: Vec<Endpoint>,
    /// Ecto schemas.
    pub schemas: Vec<Schema>,
    /// The migration, for files under `priv/<repo>/migrations/`.
    pub migration: Option<Migration>,
    /// `~p` uses.
    pub verified: Vec<VerifiedUse>,
}

/// Build counters, for the cost report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildStats {
    /// Source files considered.
    pub files: u32,
    /// Files read this build (changed or new).
    pub read: u32,
    /// Files parsed this build.
    pub parsed: u32,
    /// Files whose facts came from the previous build.
    pub reused: u32,
    /// Wall time of the build.
    pub micros: u64,
}

/// A project's framework facts.
#[derive(Clone, Debug, Default)]
pub struct FrameworkFacts {
    /// Project root.
    pub root: PathBuf,
    /// Active rule sets.
    pub adapters: Adapters,
    /// Files, sorted by path.
    pub files: Vec<Arc<FileFacts>>,
    /// Dev-config keys set to `true` (for `Application.compile_env` in routers).
    pub dev_flags: Vec<String>,
    /// (module name, file index, module index), sorted by name.
    modules: Vec<(String, u32, u32)>,
    /// What the build did.
    pub stats: BuildStats,
}

/// A located fact: the file it is in and where.
#[derive(Clone, Copy, Debug)]
pub struct At<'a> {
    /// The file.
    pub file: &'a FileFacts,
    /// The position in it.
    pub pos: Pos,
}

/// Byte markers that make a file worth parsing.
const MARKERS: &[&[u8]] = &[
    b"Phoenix.Router",
    b":router",
    b"Phoenix.Endpoint",
    b"attr :",
    b"slot :",
    b"embed_templates",
    b"Ecto.Schema",
    b"embedded_schema",
    b"Ecto.Migration",
    b"__using__",
    b"~H",
];

/// Directories under the root the build does not walk.
const SKIP: &[&str] = &["deps", "assets", "node_modules", "cover", "doc", "tmp"];

impl FrameworkFacts {
    /// Builds the facts for the project at `root`, reusing unchanged files' facts from
    /// `prev` (same root). Runs synchronously: call it off the UI thread.
    pub fn build(root: &Path, prev: Option<&FrameworkFacts>) -> FrameworkFacts {
        let t0 = Instant::now();
        let adapters = Adapters::detect(root);
        let mut out = FrameworkFacts {
            root: root.to_path_buf(),
            adapters,
            ..FrameworkFacts::default()
        };
        if !adapters.any() {
            out.stats.micros = t0.elapsed().as_micros() as u64;
            return out;
        }
        out.dev_flags = dev_flags(root);
        let prev = prev.filter(|p| p.root == root);
        let flags_same = prev.is_some_and(|p| p.dev_flags == out.dev_flags);
        let mut paths: Vec<(PathBuf, bool)> = Vec::new();
        walk(root, root, &mut paths);
        if adapters.live_view {
            let pc = root.join("deps/phoenix_live_view/lib/phoenix_component.ex");
            if pc.is_file() {
                paths.push((pc, true));
            }
        }
        paths.sort();
        // Reuse what is unchanged; read the rest, on several threads when there is a lot.
        let mut slots: Vec<Option<Arc<FileFacts>>> = Vec::with_capacity(paths.len());
        let mut todo: Vec<(usize, PathBuf, bool, (u64, u64))> = Vec::new();
        for (path, is_dep) in paths {
            out.stats.files += 1;
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let stamp = (
                meta.len(),
                meta.modified()
                    .ok()
                    .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos() as u64),
            );
            if let Some(p) = prev
                && let Ok(i) = p.files.binary_search_by(|f| f.path.as_path().cmp(&path))
            {
                let old = &p.files[i];
                if old.stamp == stamp && (flags_same || old.routers.is_empty()) {
                    out.stats.reused += 1;
                    slots.push(Some(old.clone()));
                    continue;
                }
            }
            todo.push((slots.len(), path, is_dep, stamp));
            slots.push(None);
        }
        let threads = if todo.len() >= 64 {
            std::thread::available_parallelism()
                .map_or(1, |n| n.get())
                .clamp(1, 4)
        } else {
            1
        };
        let chunk = todo.len().div_ceil(threads).max(1);
        let flags = &out.dev_flags;
        let done: Vec<Vec<(usize, FileFacts)>> = std::thread::scope(|sc| {
            let handles: Vec<_> = todo
                .chunks(chunk)
                .map(|part| {
                    sc.spawn(move || {
                        let mut parser = Parser::new();
                        let _ = parser.set_language(&crate::elixir_language());
                        let mut res = Vec::with_capacity(part.len());
                        for (slot, path, is_dep, stamp) in part {
                            let Ok(src) = std::fs::read(path) else {
                                continue;
                            };
                            let mut f = FileFacts {
                                path: path.clone(),
                                is_dependency: *is_dep,
                                stamp: *stamp,
                                ..FileFacts::default()
                            };
                            file_facts(&mut f, &src, &mut parser, flags, root);
                            res.push((*slot, f));
                        }
                        res
                    })
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        for (slot, f) in done.into_iter().flatten() {
            out.stats.read += 1;
            if f.parsed {
                out.stats.parsed += 1;
            }
            slots[slot] = Some(Arc::new(f));
        }
        out.files = slots.into_iter().flatten().collect();
        out.index_modules();
        out.stats.micros = t0.elapsed().as_micros() as u64;
        out
    }

    /// Facts from sources in memory (tests, fuzzing): `(path, text)` pairs, all project
    /// files, every adapter on.
    pub fn from_sources(root: &Path, sources: &[(PathBuf, &str)]) -> FrameworkFacts {
        let mut out = FrameworkFacts {
            root: root.to_path_buf(),
            adapters: Adapters {
                phoenix: true,
                live_view: true,
                ecto: true,
                ecto_sql: true,
            },
            ..FrameworkFacts::default()
        };
        let mut parser = Parser::new();
        let _ = parser.set_language(&crate::elixir_language());
        let mut sorted: Vec<&(PathBuf, &str)> = sources.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        for (path, text) in sorted {
            let mut f = FileFacts {
                path: path.clone(),
                is_dependency: path.components().any(|c| c.as_os_str() == "deps"),
                ..FileFacts::default()
            };
            file_facts(&mut f, text.as_bytes(), &mut parser, &[], root);
            out.files.push(Arc::new(f));
        }
        out.index_modules();
        out
    }

    fn index_modules(&mut self) {
        self.modules.clear();
        for (fi, f) in self.files.iter().enumerate() {
            for (mi, m) in f.modules.iter().enumerate() {
                self.modules.push((m.name.clone(), fi as u32, mi as u32));
            }
        }
        self.modules.sort();
    }

    /// The file facts for `path`.
    pub fn file(&self, path: &Path) -> Option<&FileFacts> {
        self.files
            .binary_search_by(|f| f.path.as_path().cmp(path))
            .ok()
            .map(|i| &*self.files[i])
    }

    /// A module's facts and its file (the project's definition first, if a dependency
    /// defines the same name).
    pub fn module(&self, name: &str) -> Option<(&FileFacts, &ModuleFacts)> {
        let lo = self.modules.partition_point(|(n, _, _)| n.as_str() < name);
        self.modules[lo..]
            .iter()
            .take_while(|(n, _, _)| n == name)
            .map(|&(_, fi, mi)| {
                let f = &*self.files[fi as usize];
                (f, &f.modules[mi as usize])
            })
            .min_by_key(|(f, _)| f.is_dependency)
    }

    /// The innermost module of `path` whose lines contain `line`.
    pub fn module_at(&self, path: &Path, line: u32) -> Option<&ModuleFacts> {
        self.file(path)?
            .modules
            .iter()
            .filter(|m| m.lines.0 <= line && line <= m.lines.1)
            .max_by_key(|m| m.lines.0)
    }

    /// Phoenix's component-call checks on the text of `path` as it is now: the `~H`
    /// regions of an `.ex` file, or a whole `.heex` template, each against the components
    /// its module can call. The messages are Phoenix's own (`missing required attribute
    /// "x" for component M.f/1`). Runs in microseconds per region; call it off the UI
    /// thread all the same.
    pub fn check_heex(&self, path: &Path, text: &str) -> Vec<Problem> {
        let b = text.as_bytes();
        let template = path.extension().is_some_and(|e| e == "heex");
        let mut out = Vec::new();
        let regions = heex::regions(b, template);
        if regions.is_empty() {
            return out;
        }
        let mut lines = vec![0usize];
        lines.extend(memchr::memchr_iter(b'\n', b).map(|i| i + 1));
        for (rs, re) in regions {
            let line = lines.partition_point(|&s| s <= rs).saturating_sub(1) as u32;
            let owner = if template {
                self.template_owner(path)
            } else {
                self.module_at(path, line)
            };
            let Some(module) = owner else {
                continue;
            };
            let scope = self.scope_of(module);
            let tags = heex::tags(b, rs, re);
            heex::check(
                &tags,
                |t| {
                    self.resolve_component(module, &scope, t).map(|(m, c)| {
                        let mut fa = String::with_capacity(m.name.len() + c.name.len() + 3);
                        fa.push_str(&m.name);
                        fa.push('.');
                        fa.push_str(&c.name);
                        fa.push_str("/1");
                        (c, fa)
                    })
                },
                &mut out,
            );
        }
        out
    }

    /// The module a `.heex` template belongs to: one whose `embed_templates` pattern
    /// matches it, or a module in a same-named `.ex` file beside it (colocated LiveView
    /// templates).
    pub fn template_owner(&self, path: &Path) -> Option<&ModuleFacts> {
        let dir = path.parent()?;
        let fname = path.file_name()?.to_str()?;
        let stem = fname.split('.').next().unwrap_or(fname);
        for f in self.files.iter().filter(|f| !f.is_dependency) {
            let Some(fdir) = f.path.parent() else {
                continue;
            };
            for m in &f.modules {
                for pat in &m.templates {
                    if glob_matches(&fdir.join(pat), path) {
                        return Some(m);
                    }
                }
            }
            if fdir == dir
                && f.path.extension().is_some_and(|e| e == "ex")
                && f.path.file_stem().and_then(|s| s.to_str()) == Some(stem)
                && let Some(m) = f.modules.first()
            {
                return Some(m);
            }
        }
        None
    }

    /// What `module` can call as `<.name>` and which aliases it sees: its own imports and
    /// aliases plus what its `use`s inject, followed through `quote`/`unquote` (bounded).
    pub fn scope_of(&self, module: &ModuleFacts) -> Scope {
        let mut s = Scope {
            imports: module.imports.clone(),
            aliases: module.aliases.clone(),
        };
        for (u, which) in &module.uses {
            self.inject(u, which.as_deref(), &mut s, 0);
        }
        s
    }

    fn inject(&self, used: &str, which: Option<&str>, s: &mut Scope, depth: u32) {
        if depth > 6 {
            return;
        }
        match used {
            "Phoenix.Component" | "Phoenix.LiveView" | "Phoenix.LiveComponent" => {
                push_unique(&mut s.imports, "Phoenix.Component");
                return;
            }
            _ => {}
        }
        let Some((_, m)) = self.module(used) else {
            return;
        };
        let fname = match which {
            Some(w) if m.using_dispatch || m.quotes.iter().any(|(n, _)| n == w) => w,
            _ => "__using__",
        };
        self.splice(m, fname, s, depth);
    }

    fn splice(&self, m: &ModuleFacts, fname: &str, s: &mut Scope, depth: u32) {
        if depth > 6 {
            return;
        }
        let Some((_, inj)) = m.quotes.iter().find(|(n, _)| n == fname) else {
            return;
        };
        for i in &inj.imports {
            push_unique(&mut s.imports, i);
        }
        for a in &inj.aliases {
            s.aliases.pairs.push(a.clone());
        }
        for (u, w) in &inj.uses {
            self.inject(u, w.as_deref(), s, depth + 1);
        }
        for sp in &inj.splices {
            self.splice(m, sp, s, depth + 1);
        }
    }

    /// The component a HEEx tag in `from` calls, with its module. Local components first,
    /// then imports in order; remote tags expand aliases. `None` if the scope does not
    /// prove it (see [`FrameworkFacts::component_anywhere`] for a looser lookup).
    pub fn resolve_component<'a>(
        &'a self,
        from: &ModuleFacts,
        scope: &Scope,
        tag: &TagName,
    ) -> Option<(&'a ModuleFacts, &'a Component)> {
        match tag {
            TagName::Local(name) => {
                if let Some(r) = self.component_in(&from.name, name, true) {
                    return Some(r);
                }
                scope
                    .imports
                    .iter()
                    .find_map(|i| self.component_in(i, name, false))
            }
            TagName::Remote(written, name) => {
                let full = scope.aliases.expand(written);
                self.component_in(&full, name, false)
                    .or_else(|| self.component_in(written, name, false))
            }
            TagName::Slot(_) => None,
        }
    }

    fn component_in(
        &self,
        module: &str,
        name: &str,
        private_ok: bool,
    ) -> Option<(&ModuleFacts, &Component)> {
        let (_, m) = self.module(module)?;
        let c = m
            .components
            .iter()
            .find(|c| c.name == name && (private_ok || !c.private))?;
        Some((m, c))
    }

    /// Any public component called `name` whose module's last segments end with
    /// `module_suffix` (or any module, if `None`): the fallback for navigation.
    pub fn component_anywhere(
        &self,
        module_suffix: Option<&str>,
        name: &str,
    ) -> Vec<(&FileFacts, &ModuleFacts, &Component)> {
        let mut out = Vec::new();
        for f in &self.files {
            for m in &f.modules {
                if let Some(suf) = module_suffix {
                    let ok = m.name == suf
                        || (m.name.ends_with(suf)
                            && m.name.as_bytes().get(m.name.len() - suf.len() - 1) == Some(&b'.'));
                    if !ok {
                        continue;
                    }
                }
                for c in m.components.iter().filter(|c| c.name == name && !c.private) {
                    out.push((&**f, m, c));
                }
            }
        }
        out.sort_by_key(|(f, _, _)| f.is_dependency);
        out
    }

    /// Components `from` can call as `<.name>` (local, then imported), for completion.
    pub fn callable_components<'a>(
        &'a self,
        from: &ModuleFacts,
        scope: &Scope,
    ) -> Vec<(&'a ModuleFacts, &'a Component)> {
        let mut out: Vec<(&ModuleFacts, &Component)> = Vec::new();
        let mut push = |m: &'a ModuleFacts, c: &'a Component| {
            if !out.iter().any(|(_, x)| x.name == c.name) {
                out.push((m, c));
            }
        };
        if let Some((_, m)) = self.module(&from.name) {
            for c in &m.components {
                push(m, c);
            }
        }
        for i in &scope.imports {
            if let Some((_, m)) = self.module(i) {
                for c in m.components.iter().filter(|c| !c.private) {
                    push(m, c);
                }
            }
        }
        out
    }

    /// Every router with its file, the conventional `router.ex` first.
    pub fn routers(&self) -> Vec<(&FileFacts, &Router)> {
        let mut out: Vec<(&FileFacts, &Router)> = self
            .files
            .iter()
            .filter(|f| !f.is_dependency)
            .flat_map(|f| f.routers.iter().map(move |r| (&**f, r)))
            .collect();
        out.sort_by_key(|(f, _)| !router::conventional_router(&f.path));
        out
    }

    /// Endpoint socket rows (the tail of `mix phx.routes`).
    pub fn sockets(&self) -> Vec<(&FileFacts, &Route)> {
        self.files
            .iter()
            .filter(|f| !f.is_dependency)
            .flat_map(|f| {
                f.endpoints
                    .iter()
                    .flat_map(move |e| e.sockets.iter().map(move |s| (&**f, s)))
            })
            .collect()
    }

    /// Every `~p` use in the project.
    pub fn verified_uses(&self) -> impl Iterator<Item = (&FileFacts, &VerifiedUse)> {
        self.files
            .iter()
            .filter(|f| !f.is_dependency)
            .flat_map(|f| f.verified.iter().map(move |u| (&**f, u)))
    }

    /// The routes a written `~p` path can mean, best first (GET first among equals).
    pub fn routes_for_path(&self, written: &str) -> Vec<(&FileFacts, &Route)> {
        let mut scored: Vec<(u32, bool, &FileFacts, &Route)> = Vec::new();
        for (f, r) in self.routers() {
            for route in &r.routes {
                if route.kind == RouteKind::Macro {
                    continue;
                }
                if let Some(s) = verified::match_score(written, &route.path) {
                    scored.push((s, route.verb == "GET", f, route));
                }
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        let Some(best) = scored.first().map(|s| s.0) else {
            return Vec::new();
        };
        scored
            .into_iter()
            .filter(|s| s.0 == best)
            .map(|(_, _, f, r)| (f, r))
            .collect()
    }

    /// The `~p` uses whose best match includes a route with this path.
    pub fn uses_of_path(&self, path: &str) -> Vec<(&FileFacts, &VerifiedUse)> {
        let paths = self.route_paths();
        let Some(want) = paths.iter().position(|p| *p == path) else {
            return Vec::new();
        };
        let uses: Vec<(&FileFacts, &VerifiedUse)> = self.verified_uses().collect();
        let written: Vec<&str> = uses.iter().map(|(_, u)| u.written.as_str()).collect();
        let best = verified::best_matches(&written, &paths);
        uses.into_iter()
            .zip(best)
            .filter(|(_, b)| b.contains(&(want as u32)))
            .map(|(u, _)| u)
            .collect()
    }

    /// Distinct route paths of every router (macro rows excluded), in first-seen order.
    pub fn route_paths(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for (_, r) in self.routers() {
            for route in r.routes.iter().filter(|x| x.kind != RouteKind::Macro) {
                if !out.contains(&route.path.as_str()) {
                    out.push(&route.path);
                }
            }
        }
        out
    }

    /// How many `~p` uses best match each of `paths` (one pass over the uses).
    pub fn use_counts(&self, paths: &[&str]) -> Vec<u32> {
        let written: Vec<&str> = self
            .verified_uses()
            .map(|(_, u)| u.written.as_str())
            .collect();
        let mut counts = vec![0u32; paths.len()];
        for hits in verified::best_matches(&written, paths) {
            for h in hits {
                counts[h as usize] += 1;
            }
        }
        counts
    }

    /// Every schema with its file.
    pub fn schemas(&self) -> Vec<(&FileFacts, &Schema)> {
        let mut out: Vec<(&FileFacts, &Schema)> = self
            .files
            .iter()
            .filter(|f| !f.is_dependency)
            .flat_map(|f| f.schemas.iter().map(move |s| (&**f, s)))
            .collect();
        out.sort_by(|a, b| a.1.module.cmp(&b.1.module));
        out
    }

    /// A schema by module name.
    pub fn schema(&self, module: &str) -> Option<(&FileFacts, &Schema)> {
        self.schemas().into_iter().find(|(_, s)| s.module == module)
    }

    /// Every migration with its file, by version.
    pub fn migrations(&self) -> Vec<(&FileFacts, &Migration)> {
        let mut out: Vec<(&FileFacts, &Migration)> = self
            .files
            .iter()
            .filter_map(|f| f.migration.as_ref().map(|m| (&**f, m)))
            .collect();
        out.sort_by(|a, b| (a.1.version, &a.1.repo_dir).cmp(&(b.1.version, &b.1.repo_dir)));
        out
    }

    /// Migrations that touch `table`, with the operations.
    pub fn migrations_for_table(&self, table: &str) -> Vec<(&FileFacts, &Migration, &TableOp)> {
        let mut out = Vec::new();
        for (f, m) in self.migrations() {
            for op in m.ops.iter().filter(|o| o.table == table) {
                out.push((f, m, op));
            }
        }
        out
    }
}

/// What a module sees: imports and aliases, its own and injected.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// Modules whose public components `<.name>` can call, in lookup order.
    pub imports: Vec<String>,
    /// Aliases for `<Alias.name>` calls.
    pub aliases: Aliases,
}

fn push_unique(v: &mut Vec<String>, s: &str) {
    if !v.iter().any(|x| x == s) {
        v.push(s.to_owned());
    }
}

/// `dir/*` and `dir/*.html` style patterns from `embed_templates`.
fn glob_matches(pattern: &Path, path: &Path) -> bool {
    let (Some(pdir), Some(pname)) = (
        pattern.parent(),
        pattern.file_name().and_then(|n| n.to_str()),
    ) else {
        return false;
    };
    if path.parent() != Some(pdir) {
        return false;
    }
    let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !fname.ends_with(".heex") {
        return false;
    }
    match pname.split_once('*') {
        Some((pre, post)) => {
            let base = fname.trim_end_matches(".heex");
            fname.starts_with(pre)
                && (post.is_empty() || base.ends_with(post) || fname.ends_with(post))
        }
        None => fname.starts_with(pname),
    }
}

/// Keys set to `true` in `config/config.exs` and `config/dev.exs` (`dev_routes: true`).
fn dev_flags(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for f in ["config/config.exs", "config/dev.exs"] {
        let Ok(t) = std::fs::read_to_string(root.join(f)) else {
            continue;
        };
        for (i, _) in t.match_indices(": true") {
            let b = t.as_bytes();
            let mut s = i;
            while s > 0 && (b[s - 1].is_ascii_alphanumeric() || b[s - 1] == b'_') {
                s -= 1;
            }
            if s < i {
                push_unique(&mut out, &t[s..i]);
            }
        }
    }
    out.sort();
    out
}

/// Project sources under `dir` (not `deps/`, `_build/` and the like).
fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, bool)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name();
        let Some(n) = name.to_str() else { continue };
        if ft.is_dir() {
            if n.starts_with('.')
                || crate::SKIP_DIRS.contains(&n)
                || (dir == root && SKIP.contains(&n))
                || (n == "static" && dir.file_name().is_some_and(|d| d == "priv"))
            {
                continue;
            }
            walk(root, &e.path(), out);
        } else if ft.is_file()
            && (n.ends_with(".ex") || n.ends_with(".exs") || n.ends_with(".heex"))
        {
            out.push((e.path(), false));
        }
    }
}

fn file_facts(
    f: &mut FileFacts,
    src: &[u8],
    parser: &mut Parser,
    dev_flags: &[String],
    root: &Path,
) {
    if !f.is_dependency && memmem::find(src, b"~p").is_some() {
        verified::scan(src, &mut f.verified);
    }
    let is_heex = f.path.extension().is_some_and(|e| e == "heex");
    if is_heex || src.len() >= u32::MAX as usize {
        return;
    }
    if !MARKERS.iter().any(|m| memmem::find(src, m).is_some()) {
        return;
    }
    let Some(tree) = parser.parse(src, None) else {
        return;
    };
    f.parsed = true;
    let migration = migration_of(&f.path, root);
    walk_modules(tree.root_node(), src, "", f, dev_flags, migration.as_ref());
    if let (Some((version, name, repo_dir)), None) = (migration, f.migration.as_ref()) {
        // A migration file without a module we could read: keep it listed.
        f.migration = Some(Migration {
            version,
            name,
            repo_dir,
            module: None,
            ops: Vec::new(),
        });
    }
}

/// `priv/<repo>/migrations/<version>_<name>.exs` → (version, name, repo dir).
fn migration_of(path: &Path, root: &Path) -> Option<(u64, String, String)> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<&str> = rel.iter().filter_map(|c| c.to_str()).collect();
    let n = parts.len();
    if n < 4 || parts[0] != "priv" || parts[n - 2] != "migrations" {
        return None;
    }
    let (v, name) = migration_file_name(parts[n - 1])?;
    Some((v, name, parts[n - 3].to_owned()))
}

fn walk_modules(
    node: Node<'_>,
    src: &[u8],
    parent: &str,
    f: &mut FileFacts,
    dev_flags: &[String],
    migration: Option<&(u64, String, String)>,
) {
    for n in syntax::named(node) {
        if syntax::call_name(n, src) == Some("defmodule") {
            let a = syntax::args(n);
            let (Some(name_node), Some(block)) = (a.pos.first().copied(), syntax::do_block(n))
            else {
                continue;
            };
            let Some(written) = syntax::alias_lit(name_node, src) else {
                continue;
            };
            let name = syntax::concat(parent, written);
            let at = syntax::pos(name_node);
            let m = module::module_facts(name.clone(), at, n, block, src);
            if router::is_router(block, src) {
                f.routers
                    .push(router::router(&name, at, block, src, dev_flags));
            }
            if router::is_endpoint(block, src) {
                f.endpoints.push(router::endpoint(&name, block, src));
            }
            if ecto::is_schema(block, src)
                && let Some(s) = ecto::schema(&name, at, block, src, &m.aliases, &m.functions)
            {
                f.schemas.push(s);
            }
            if let Some((version, mname, repo_dir)) = migration
                && f.migration.is_none()
            {
                let mut ops = Vec::new();
                ecto::migration_ops(block, src, &mut ops, 0);
                f.migration = Some(Migration {
                    version: *version,
                    name: mname.clone(),
                    repo_dir: repo_dir.clone(),
                    module: Some(name.clone()),
                    ops,
                });
            }
            f.modules.push(m);
            walk_modules(block, src, &name, f, dev_flags, migration);
        } else if matches!(n.kind(), "call" | "block" | "do_block") {
            // Modules inside `if`/`for`/`quote` at top level are rare; follow calls one level.
            if syntax::call_name(n, src).is_some_and(|c| c == "if" || c == "unless")
                && let Some(b) = syntax::do_block(n)
            {
                walk_modules(b, src, parent, f, dev_flags, migration);
            }
        }
    }
}
