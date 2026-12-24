//! Provisional application model from files alone (spec MX-01, untrusted projects).
//!
//! Nothing is executed: `mix.exs` files are parsed with the `ide-index` tree-sitter
//! grammar and only literal values are read. Rules (ADR 0132):
//!
//! - **Mix root:** the opened folder if it has a `mix.exs`. Otherwise the project opens in
//!   file mode, listing direct subfolders that have one as candidates.
//! - **Umbrella:** `apps_path:` given as a string literal; or `apps_path:` given by code
//!   (then `"apps"` if that folder exists); or no `app:` key and an `apps/` folder with at
//!   least one `<child>/mix.exs`. Children: subfolders of the apps path with a `mix.exs`,
//!   filtered by a literal `apps:` list, sorted by name.
//! - **Per app:** `app:` (atom literal or a module attribute holding one; else the folder
//!   name, flagged), `version:`, `elixirc_paths:` / `erlc_paths:` / `test_paths:` (literal
//!   list, a module attribute, or a local helper whose every clause returns a literal list:
//!   the union, flagged inexact; else Mix's default), `deps:` (literal list inline or from a
//!   `deps/0` helper; tuples whose name is an atom literal; options read when literal).
//!
//! Cost: one read and one tree-sitter parse per `mix.exs` (≈ 0.1 ms for a typical file);
//! a directory listing of the apps path for umbrellas.

use std::path::{Path, PathBuf};

use ide_index::ParsedFile;
use tree_sitter::Node;

use super::{App, Dep, DepOptions, FileModeReason, Origin, ProjectModel};

/// `mix.exs` files larger than this are not parsed (treated as unreadable).
const MAX_MIX_EXS: u64 = 1 << 20;

/// Bound on helper-call indirection when resolving a value (`deps: deps()` is one).
const MAX_DEPTH: u32 = 4;

/// Detects the provisional model of the project at `root`. Never fails: missing or
/// unreadable files lead to [`Origin::FileMode`] or flagged guesses. Spawns nothing.
pub fn detect(root: &Path) -> ProjectModel {
    // The same canonical form as the trust store's roots and the probe's model.
    let root = crate::trust::canonical_root(root).unwrap_or_else(|_| root.to_owned());
    let Some(top) = read_mix_exs(&root) else {
        return ProjectModel {
            origin: Origin::FileMode(FileModeReason::NoMixProject {
                candidates: candidates(&root),
            }),
            root,
            umbrella: false,
            apps_path: None,
            apps: Vec::new(),
            probe: None,
        };
    };
    let apps_path = match &top.apps_path {
        Lit::Value(p) => Some(p.clone()),
        Lit::Dynamic => root.join("apps").is_dir().then(|| "apps".to_owned()),
        Lit::Absent => (matches!(top.app, Lit::Absent) && has_child_project(&root.join("apps")))
            .then(|| "apps".to_owned()),
    };
    let apps = match &apps_path {
        Some(p) => children(&root, p, &top.apps),
        None => vec![top.into_app(root.clone())],
    };
    ProjectModel {
        umbrella: apps_path.is_some(),
        root,
        origin: Origin::Provisional,
        apps_path,
        apps,
        probe: None,
    }
}

fn read_mix_exs(dir: &Path) -> Option<MixExs> {
    let path = dir.join("mix.exs");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    if meta.len() > MAX_MIX_EXS {
        return Some(MixExs::default());
    }
    let text = std::fs::read_to_string(&path).ok()?;
    Some(MixExs::parse(&text))
}

/// How deep below the opened folder [`mix_roots_below`] looks (`a/b/c/mix.exs`).
const ROOTS_DEPTH: usize = 3;
/// How many folders [`mix_roots_below`] reads at most: it runs when a folder opens.
const ROOTS_DIRS: usize = 2000;
/// Folders [`mix_roots_below`] never enters (besides hidden ones): dependencies and build
/// output hold other projects' `mix.exs`.
const ROOTS_SKIP: &[&str] = &["deps", "_build", "node_modules", "target", "cover"];

/// Mix projects below `root` (ELS-01, ADR 1085): folders with a `mix.exs`, at most
/// three levels down, sorted. Never enters `deps`, `_build`, `node_modules`, `target`,
/// `cover`, hidden folders (`.git`, `.expert`, `.elixir_ls`) or symbolic links, nor a
/// project it found (an umbrella's apps belong to it); stops after 2000 folders. Reads
/// directories only.
pub fn mix_roots_below(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut level = vec![root.to_owned()];
    let mut read = 0;
    for _ in 0..ROOTS_DEPTH {
        let mut next = Vec::new();
        for dir in level {
            if read == ROOTS_DIRS {
                break;
            }
            read += 1;
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                // `file_type` does not follow symbolic links.
                if !e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') || ROOTS_SKIP.contains(&name.as_ref()) {
                    continue;
                }
                let p = e.path();
                if p.join("mix.exs").is_file() {
                    out.push(p);
                } else {
                    next.push(p);
                }
            }
        }
        next.sort();
        level = next;
    }
    out.sort();
    out
}

fn candidates(root: &Path) -> Vec<PathBuf> {
    mix_roots_below(root)
}

fn has_child_project(apps: &Path) -> bool {
    std::fs::read_dir(apps)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| e.path().join("mix.exs").is_file())
}

fn children(root: &Path, apps_path: &str, filter: &Lit<Vec<String>>) -> Vec<App> {
    let dir = root.join(apps_path);
    let mut dirs: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().into_string().ok()?;
            p.join("mix.exs").is_file().then_some((name, p))
        })
        .filter(|(name, _)| match filter {
            Lit::Value(only) => only.iter().any(|a| a == name),
            _ => true,
        })
        .collect();
    dirs.sort();
    dirs.into_iter()
        .map(|(_, p)| read_mix_exs(&p).unwrap_or_default().into_app(p))
        .collect()
}

/// What a `.formatter.exs` says about which files `mix format` formats, read statically
/// (ADR 1086). `None`: the key is absent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FormatterExs {
    pub inputs: Option<Vec<String>>,
    pub excludes: Option<Vec<String>>,
    pub subdirectories: Option<Vec<String>>,
}

/// Reads `inputs`, `excludes` and `subdirectories` from a `.formatter.exs` whose value is
/// a keyword list. `Err` names the first of them that is computed by code (or that the
/// file's value is not a literal list): only evaluating the file would tell.
pub(crate) fn formatter_exs(text: &str) -> Result<FormatterExs, String> {
    let file = ParsedFile::new(text);
    let src = text.as_bytes();
    let mut cx = Cx {
        src,
        defs: Vec::new(),
        attrs: Vec::new(),
    };
    let root = file.tree().root_node();
    cx.collect(root);
    let Some(value) = cx.kids(root).last().copied() else {
        return Ok(FormatterExs::default());
    };
    let Some((items, true)) = cx.list(value, 0) else {
        return Err("the file's value is computed".into());
    };
    let mut out = FormatterExs::default();
    for (key, value) in items.iter().filter_map(|n| cx.pair(*n)) {
        let slot = match key {
            "inputs" => &mut out.inputs,
            "excludes" => &mut out.excludes,
            "subdirectories" => &mut out.subdirectories,
            _ => continue,
        };
        match cx.paths(value) {
            Lit::Value(Paths { list, exact: true }) => *slot = Some(list),
            _ => return Err(format!("`{key}` is computed")),
        }
    }
    Ok(out)
}

/// A statically read value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Lit<T> {
    /// The key is not there.
    #[default]
    Absent,
    /// A literal (or a literal reached through attributes and helpers).
    Value(T),
    /// Present, but computed by code.
    Dynamic,
}

/// A list of strings with its exactness.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Paths {
    list: Vec<String>,
    exact: bool,
}

/// What one `mix.exs` says statically.
#[derive(Debug, Default)]
struct MixExs {
    app: Lit<String>,
    version: Lit<String>,
    apps_path: Lit<String>,
    apps: Lit<Vec<String>>,
    elixirc_paths: Lit<Paths>,
    erlc_paths: Lit<Paths>,
    test_paths: Lit<Paths>,
    deps: Lit<(Vec<Dep>, bool)>,
}

impl MixExs {
    fn parse(text: &str) -> Self {
        let file = ParsedFile::new(text);
        let src = text.as_bytes();
        let mut cx = Cx {
            src,
            defs: Vec::new(),
            attrs: Vec::new(),
        };
        cx.collect(file.tree().root_node());
        let Some(project) = cx.def_bodies("project").next() else {
            return Self::default();
        };
        let Some((items, _)) = cx.list(project, 0) else {
            return Self::default();
        };
        let mut out = Self::default();
        for (key, value) in items.iter().filter_map(|n| cx.pair(*n)) {
            match key {
                "app" => out.app = cx.atom_value(value),
                "version" => out.version = cx.string_value(value),
                "apps_path" => out.apps_path = cx.string_value(value),
                "apps" => {
                    out.apps = match cx.list(value, 0) {
                        Some((xs, true)) => {
                            let atoms: Option<Vec<String>> =
                                xs.iter().map(|x| cx.atom(*x)).collect();
                            atoms.map_or(Lit::Dynamic, Lit::Value)
                        }
                        _ => Lit::Dynamic,
                    }
                }
                "elixirc_paths" => out.elixirc_paths = cx.paths(value),
                "erlc_paths" => out.erlc_paths = cx.paths(value),
                "test_paths" => out.test_paths = cx.paths(value),
                "deps" => out.deps = cx.deps(value),
                _ => {}
            }
        }
        out
    }

    fn into_app(self, dir: PathBuf) -> App {
        let paths = |l: Lit<Paths>, default: &str| match l {
            Lit::Value(p) => p,
            Lit::Absent => Paths {
                list: vec![default.to_owned()],
                exact: true,
            },
            Lit::Dynamic => Paths {
                list: vec![default.to_owned()],
                exact: false,
            },
        };
        let (name, name_declared) = match self.app {
            Lit::Value(a) => (a, true),
            _ => (
                dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                false,
            ),
        };
        let src = paths(self.elixirc_paths, "lib");
        let erl = paths(self.erlc_paths, "src");
        let test = paths(self.test_paths, "test");
        let (deps, deps_exact) = match self.deps {
            Lit::Value(d) => d,
            Lit::Absent => (Vec::new(), true),
            Lit::Dynamic => (Vec::new(), false),
        };
        App {
            name,
            name_declared,
            dir,
            version: match self.version {
                Lit::Value(v) => Some(v),
                _ => None,
            },
            paths_exact: src.exact && erl.exact && test.exact,
            source_paths: src.list,
            erlang_paths: erl.list,
            test_paths: test.list,
            deps,
            deps_exact,
        }
    }
}

/// Parse context: the source, every `def`/`defp` body and module attribute in the file.
struct Cx<'t> {
    src: &'t [u8],
    defs: Vec<(&'t str, Node<'t>)>,
    attrs: Vec<(&'t str, Node<'t>)>,
}

impl<'t> Cx<'t> {
    fn text(&self, n: Node<'t>) -> &'t str {
        n.utf8_text(self.src).unwrap_or("")
    }

    /// Named children except comments.
    fn kids(&self, n: Node<'t>) -> Vec<Node<'t>> {
        let mut c = n.walk();
        n.named_children(&mut c)
            .filter(|k| k.kind() != "comment")
            .collect()
    }

    fn collect(&mut self, n: Node<'t>) {
        if n.kind() == "call" {
            self.def(n);
        } else if n.kind() == "unary_operator" {
            self.attr(n);
        }
        for k in self.kids(n) {
            self.collect(k);
        }
    }

    /// `def name ... do body end` / `def name(...), do: body` → (name, body).
    fn def(&mut self, n: Node<'t>) {
        let Some(target) = n.child_by_field_name("target") else {
            return;
        };
        if !matches!(self.text(target), "def" | "defp") {
            return;
        }
        let Some(args) = self.kids(n).into_iter().find(|k| k.kind() == "arguments") else {
            return;
        };
        let args_kids = self.kids(args);
        let Some(head) = args_kids.first() else {
            return;
        };
        let head = match head.kind() {
            "binary_operator" => head.child_by_field_name("left").unwrap_or(*head), // `when`
            _ => *head,
        };
        let name = match head.kind() {
            "identifier" => self.text(head),
            "call" => match head.child_by_field_name("target") {
                Some(t) if t.kind() == "identifier" => self.text(t),
                _ => return,
            },
            _ => return,
        };
        let body = if let Some(block) = self.kids(n).into_iter().find(|k| k.kind() == "do_block") {
            self.kids(block).last().copied()
        } else {
            args_kids
                .iter()
                .find(|k| k.kind() == "keywords")
                .and_then(|kw| {
                    self.kids(*kw)
                        .into_iter()
                        .filter_map(|p| self.pair(p))
                        .find(|(k, _)| *k == "do")
                        .map(|(_, v)| v)
                })
        };
        if let Some(body) = body {
            self.defs.push((name, body));
        }
    }

    /// `@name value` at module level.
    fn attr(&mut self, n: Node<'t>) {
        let Some(op) = n.child_by_field_name("operator") else {
            return;
        };
        if self.text(op) != "@" {
            return;
        }
        let Some(call) = n.child_by_field_name("operand") else {
            return;
        };
        if call.kind() != "call" {
            return;
        }
        let (Some(target), Some(args)) = (
            call.child_by_field_name("target"),
            self.kids(call)
                .into_iter()
                .find(|k| k.kind() == "arguments"),
        ) else {
            return;
        };
        if let [value] = self.kids(args)[..] {
            self.attrs.push((self.text(target), value));
        }
    }

    fn def_bodies<'s>(&'s self, name: &'s str) -> impl Iterator<Item = Node<'t>> + 's {
        self.defs
            .iter()
            .filter(move |(n, _)| *n == name)
            .map(|(_, b)| *b)
    }

    /// Follows `@attr` to its value (once).
    fn deref(&self, n: Node<'t>) -> Node<'t> {
        if n.kind() == "unary_operator"
            && n.child_by_field_name("operator")
                .is_some_and(|o| self.text(o) == "@")
            && let Some(id) = n.child_by_field_name("operand")
            && id.kind() == "identifier"
        {
            let name = self.text(id);
            if let Some((_, v)) = self.attrs.iter().rev().find(|(a, _)| *a == name) {
                return *v;
            }
        }
        n
    }

    /// `key: value` → ("key", value).
    fn pair(&self, n: Node<'t>) -> Option<(&'t str, Node<'t>)> {
        if n.kind() != "pair" {
            return None;
        }
        let key = n.child_by_field_name("key")?;
        let value = n.child_by_field_name("value")?;
        Some((self.text(key).trim_end().trim_end_matches(':'), value))
    }

    /// The elements of a list value: a literal (keyword pairs flattened), an attribute, or
    /// a local helper call whose every clause returns one (union; inexact if more than one
    /// clause or any inner value is inexact).
    fn list(&self, n: Node<'t>, depth: u32) -> Option<(Vec<Node<'t>>, bool)> {
        let n = self.deref(n);
        match n.kind() {
            "list" => {
                let mut out = Vec::new();
                for k in self.kids(n) {
                    if k.kind() == "keywords" {
                        out.extend(self.kids(k));
                    } else {
                        out.push(k);
                    }
                }
                Some((out, true))
            }
            "call" if depth < MAX_DEPTH => {
                let target = n.child_by_field_name("target")?;
                if target.kind() != "identifier" {
                    return None;
                }
                let name = self.text(target);
                let bodies: Vec<Node<'t>> = self.def_bodies(name).collect();
                if bodies.is_empty() {
                    return None;
                }
                let mut out: Vec<Node<'t>> = Vec::new();
                let mut exact = bodies.len() == 1;
                for b in bodies {
                    let (xs, e) = self.list(b, depth + 1)?;
                    exact &= e;
                    for x in xs {
                        if !out.iter().any(|o| self.text(*o) == self.text(x)) {
                            out.push(x);
                        }
                    }
                }
                Some((out, exact))
            }
            _ => None,
        }
    }

    fn string(&self, n: Node<'t>) -> Option<String> {
        let n = self.deref(n);
        if n.kind() != "string" {
            return None;
        }
        let kids = self.kids(n);
        match kids[..] {
            [] => Some(String::new()),
            [c] if c.kind() == "quoted_content" => Some(self.text(c).to_owned()),
            _ => None, // interpolation or escapes
        }
    }

    fn atom(&self, n: Node<'t>) -> Option<String> {
        let n = self.deref(n);
        (n.kind() == "atom").then(|| self.text(n).trim_start_matches(':').to_owned())
    }

    fn boolean(&self, n: Node<'t>) -> Option<bool> {
        match (n.kind(), self.text(n)) {
            ("boolean", "true") => Some(true),
            ("boolean", "false") => Some(false),
            _ => None,
        }
    }

    fn atom_value(&self, n: Node<'t>) -> Lit<String> {
        self.atom(n).map_or(Lit::Dynamic, Lit::Value)
    }

    fn string_value(&self, n: Node<'t>) -> Lit<String> {
        self.string(n).map_or(Lit::Dynamic, Lit::Value)
    }

    fn paths(&self, n: Node<'t>) -> Lit<Paths> {
        let Some((xs, exact)) = self.list(n, 0) else {
            return Lit::Dynamic;
        };
        let list: Option<Vec<String>> = xs.iter().map(|x| self.string(*x)).collect();
        list.map_or(Lit::Dynamic, |list| Lit::Value(Paths { list, exact }))
    }

    fn deps(&self, n: Node<'t>) -> Lit<(Vec<Dep>, bool)> {
        let Some((xs, mut exact)) = self.list(n, 0) else {
            return Lit::Dynamic;
        };
        let mut deps = Vec::with_capacity(xs.len());
        for x in xs {
            match self.dep(x) {
                Some(d) => deps.push(d),
                None => exact = false,
            }
        }
        Lit::Value((deps, exact))
    }

    /// `{:name, "req", opts}`, `{:name, opts}`, `{:name, "req"}`.
    fn dep(&self, n: Node<'t>) -> Option<Dep> {
        if n.kind() != "tuple" {
            return None;
        }
        let kids = self.kids(n);
        let (first, rest) = kids.split_first()?;
        let mut dep = Dep {
            name: self.atom(*first)?,
            ..Dep::default()
        };
        for k in rest {
            if let Some(s) = self.string(*k) {
                dep.requirement = Some(s);
                continue;
            }
            let pairs = match k.kind() {
                "keywords" => self.kids(*k),
                "list" => self.list(*k, MAX_DEPTH)?.0,
                _ => return None,
            };
            for (key, v) in pairs.into_iter().filter_map(|p| self.pair(p)) {
                self.option(&mut dep.options, key, v);
            }
        }
        Some(dep)
    }

    fn option(&self, o: &mut DepOptions, key: &str, v: Node<'t>) {
        let flag = |b: Option<bool>| b.unwrap_or(false);
        match key {
            "only" => {
                if let Some(a) = self.atom(v) {
                    o.only = vec![a];
                    return;
                }
                if let Some((xs, _)) = self.list(v, MAX_DEPTH)
                    && let Some(atoms) = xs.iter().map(|x| self.atom(*x)).collect()
                {
                    o.only = atoms;
                    return;
                }
            }
            "runtime" if self.boolean(v).is_some() => {
                o.runtime = self.boolean(v);
                return;
            }
            "optional" if self.boolean(v).is_some() => {
                o.optional = flag(self.boolean(v));
                return;
            }
            "in_umbrella" if self.boolean(v).is_some() => {
                o.in_umbrella = flag(self.boolean(v));
                return;
            }
            "override" if self.boolean(v).is_some() => {
                o.override_ = flag(self.boolean(v));
                return;
            }
            "path" | "git" | "github" => {
                if let Some(s) = self.string(v) {
                    let slot = match key {
                        "path" => &mut o.path,
                        "git" => &mut o.git,
                        _ => &mut o.github,
                    };
                    *slot = Some(s);
                    return;
                }
            }
            _ => {}
        }
        o.other.push((key.to_owned(), self.text(v).to_owned()));
    }
}

#[cfg(test)]
mod tests;
