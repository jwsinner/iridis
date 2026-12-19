//! Rename a function (ADR 0545): every clause of it (all arities its default arguments
//! join), its `@spec`s, local and remote calls, pipes, captures, `import … only:/except:`
//! entries, `defdelegate`s to it (given `as:` so their own name stays) and from it (given
//! `as:` so their target stays), HEEx component calls, and calls through an import that a
//! `use` injects when the `quote` doing it is in the project. A local call inside a `quote`,
//! an atom of the name (`apply/3`, a route's action) and templates whose component cannot
//! be told apart are reported, not edited.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use ide_index::SymbolTable;

use crate::facts::{self, CallSite, Facts, ImportDecl, Want};
use crate::plan::{Edits, Plan, Severity, UsageKind, file_edit};
use crate::project::{Project, Source, is_elixir};
use crate::syntax::{self, last_segment};

/// What to rename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionRename {
    /// The defining module.
    pub module: String,
    /// The name.
    pub name: String,
    /// One arity of it (its clauses with default arguments join others).
    pub arity: usize,
    /// The new name.
    pub to: String,
    /// Also `Mod.name` and `name/2` in strings, docs and comments.
    pub text: bool,
}

/// Kernel's auto-imported functions and macros (name, arity): a local definition of one of
/// these clashes with the import where it is called.
const KERNEL: &[(&str, &[usize])] = &[
    ("abs", &[1]),
    ("apply", &[2, 3]),
    ("binary_part", &[3]),
    ("binding", &[0, 1]),
    ("bit_size", &[1]),
    ("byte_size", &[1]),
    ("ceil", &[1]),
    ("dbg", &[0, 1, 2]),
    ("def", &[1, 2]),
    ("defp", &[1, 2]),
    ("destructure", &[2]),
    ("div", &[2]),
    ("elem", &[2]),
    ("exit", &[1]),
    ("floor", &[1]),
    ("function_exported?", &[3]),
    ("get_and_update_in", &[2, 3]),
    ("get_in", &[1, 2]),
    ("hd", &[1]),
    ("if", &[2]),
    ("inspect", &[1, 2]),
    ("is_atom", &[1]),
    ("is_binary", &[1]),
    ("is_bitstring", &[1]),
    ("is_boolean", &[1]),
    ("is_exception", &[1, 2]),
    ("is_float", &[1]),
    ("is_function", &[1, 2]),
    ("is_integer", &[1]),
    ("is_list", &[1]),
    ("is_map", &[1]),
    ("is_map_key", &[2]),
    ("is_nil", &[1]),
    ("is_number", &[1]),
    ("is_pid", &[1]),
    ("is_port", &[1]),
    ("is_reference", &[1]),
    ("is_struct", &[1, 2]),
    ("is_tuple", &[1]),
    ("length", &[1]),
    ("macro_exported?", &[3]),
    ("make_ref", &[0]),
    ("map_size", &[1]),
    ("match?", &[2]),
    ("max", &[2]),
    ("min", &[2]),
    ("node", &[0, 1]),
    ("pop_in", &[1, 2]),
    ("put_elem", &[3]),
    ("put_in", &[2, 3]),
    ("raise", &[1, 2]),
    ("rem", &[2]),
    ("reraise", &[2, 3]),
    ("round", &[1]),
    ("self", &[0]),
    ("send", &[2]),
    ("spawn", &[1, 3]),
    ("spawn_link", &[1, 3]),
    ("spawn_monitor", &[1, 3]),
    ("struct", &[1, 2]),
    ("struct!", &[1, 2]),
    ("tap", &[2]),
    ("then", &[2]),
    ("throw", &[1]),
    ("tl", &[1]),
    ("to_charlist", &[1]),
    ("to_string", &[1]),
    ("trunc", &[1]),
    ("tuple_size", &[1]),
    ("unless", &[2]),
    ("update_in", &[2, 3]),
    ("use", &[1, 2]),
    ("var!", &[1, 2]),
];

/// Whether `name/arity` is one of Kernel's.
pub fn is_kernel(name: &str, arity: usize) -> bool {
    KERNEL.iter().any(|(n, a)| *n == name && a.contains(&arity))
}

struct Parsed {
    rel: String,
    src: Source,
    facts: Option<Facts>,
}

pub(crate) fn plan(req: &FunctionRename, project: &Project, table: Option<&SymbolTable>) -> Plan {
    let t0 = Instant::now();
    let mut plan = Plan {
        title: format!(
            "Rename function {}.{}/{} to {}",
            req.module, req.name, req.arity, req.to
        ),
        ..Plan::default()
    };
    if !syntax::is_identifier(&req.to) {
        plan.conflict(
            Severity::Error,
            format!("{} is not a valid function name", req.to),
        );
        return plan;
    }
    if req.to == req.name {
        plan.conflict(Severity::Error, "The new name is the current name");
        return plan;
    }
    let seg = last_segment(&req.module).to_owned();
    let m = req.module.as_str();
    // First what quotes bring in where they are `use`d (ADR 0541): aliases of M, and
    // imports of M. Only a file with a `quote` that names M can define one.
    let (quoted, seed_scan) = project.scan_files(&[seg.as_str()], true, |_, src| {
        memchr::memmem::find(src.text.as_bytes(), b"quote")?;
        let tree = syntax::parse(&src.text)?;
        let f = facts::collect(&tree, &src.text, &Want::default());
        let imports: Vec<(String, ())> = f
            .imports
            .iter()
            .filter(|i| i.in_quote && i.module == m)
            .filter_map(|i| Some((f.module_name(i.module_ctx)?.to_owned(), ())))
            .collect();
        Some((crate::uses::seeds(&f, |x| x == m), imports))
    });
    let (alias_seeds, import_seeds): (Vec<_>, Vec<_>) = quoted.into_iter().unzip();
    plan.stats.phases.push(("seeds", t0.elapsed()));
    let t1 = Instant::now();
    let found_aliases =
        crate::uses::injections(project, alias_seeds.into_iter().flatten().collect());
    let import_seeds: Vec<(String, ())> = import_seeds.into_iter().flatten().collect();
    // Modules whose `quote` imports M: a `use` of them imports M too, as does a `use` of a
    // module whose quote `use`s one of them.
    let via_use: BTreeSet<String> = if import_seeds.is_empty() {
        BTreeSet::new()
    } else {
        crate::uses::injections(project, import_seeds)
            .injections
            .into_keys()
            .collect()
    };
    plan.stats.phases.push(("uses", t1.elapsed()));
    let want = Want {
        function: Some(req.name.clone()),
        injected: found_aliases.injections,
    };
    // A file can only change if it has the name.
    let t1 = Instant::now();
    let (files, scan) = project.scan_files(&[req.name.as_str()], false, |rel, src| {
        let facts = if is_elixir(rel) {
            syntax::parse(&src.text).map(|t| facts::collect(&t, &src.text, &want))
        } else {
            None
        };
        Some(Parsed {
            rel: rel.to_owned(),
            src: src.clone(),
            facts,
        })
    });
    plan.stats.phases.push(("refs", t1.elapsed()));
    plan.stats.scan = scan;
    plan.stats.scan.read += seed_scan.read + found_aliases.scan.read;
    let in_m = |f: &Facts, ctx: Option<u32>| f.module_name(ctx) == Some(m);

    // The function's arities: the chosen one and those its default arguments join.
    let mut arities: BTreeSet<usize> = BTreeSet::from([req.arity]);
    loop {
        let before = arities.len();
        for p in &files {
            let Some(f) = &p.facts else { continue };
            for d in &f.defs {
                if d.name == req.name && in_m(f, d.module) && arities.iter().any(|&a| d.defines(a))
                {
                    arities.extend(d.arity - d.defaults..=d.arity);
                }
            }
        }
        if arities.len() == before {
            break;
        }
    }
    let defines = |f: &Facts, d: &facts::DefSite| {
        d.name == req.name && in_m(f, d.module) && arities.iter().any(|&a| d.defines(a))
    };
    let found = files.iter().any(|p| {
        p.facts
            .as_ref()
            .is_some_and(|f| f.defs.iter().any(|d| defines(f, d) && d.defines(req.arity)))
    });
    if !found {
        let dep = table.and_then(|t| {
            t.lookup(m, &req.name, req.arity as u8)
                .first()
                .filter(|c| c.is_dependency)
                .map(|c| t.file(c.file).path.display().to_string())
        });
        plan.conflict(
            Severity::Error,
            match dep {
                Some(p) => format!(
                    "{m}.{}/{} is defined in a dependency ({p}); dependencies are never edited",
                    req.name, req.arity
                ),
                None => format!(
                    "{m}.{}/{} is not defined in this project",
                    req.name, req.arity
                ),
            },
        );
        plan.stats.elapsed = t0.elapsed();
        return plan;
    }
    let private = files.iter().all(|p| {
        p.facts.as_ref().is_none_or(|f| {
            f.defs
                .iter()
                .filter(|d| defines(f, d))
                .all(|d| d.kind.ends_with('p'))
        })
    });
    let macro_ = files.iter().any(|p| {
        p.facts.as_ref().is_some_and(|f| {
            f.defs
                .iter()
                .any(|d| defines(f, d) && d.kind.starts_with("defmacro"))
        })
    });
    // Who defines the new name (or the old, for templates).
    let mut defines_to: BTreeMap<String, (String, BTreeSet<usize>)> = BTreeMap::new();
    let mut component_modules: BTreeSet<String> = BTreeSet::new();
    for p in &files {
        let Some(f) = &p.facts else { continue };
        for d in &f.defs {
            let Some(name) = f.module_name(d.module) else {
                continue;
            };
            if d.name == req.to {
                let hit: Vec<usize> = arities.iter().copied().filter(|&a| d.defines(a)).collect();
                if !hit.is_empty() {
                    let e = defines_to
                        .entry(name.to_owned())
                        .or_insert_with(|| (p.rel.clone(), BTreeSet::new()));
                    e.1.extend(hit);
                }
            }
            if d.name == req.name && d.defines(1) && !d.kind.ends_with('p') {
                component_modules.insert(name.to_owned());
            }
        }
    }
    if let Some((at, _)) = defines_to.get(m) {
        plan.conflict(
            Severity::Error,
            format!(
                "{m} already defines {}/{} ({at})",
                req.to,
                arities_label(&arities)
            ),
        );
    }
    let mut local_calls = false;
    // Modules calling it through an import, with the arities called.
    let mut callers: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut impl_seen = false;
    let mut partial: Vec<(String, Source, Edits)> = Vec::new();
    let heex_unique = component_modules.len() <= 1;

    for p in &files {
        let mut edits = Edits::default();
        let text = &*p.src.text;
        let Some(f) = &p.facts else {
            // A template file: `<.name …>` component calls.
            if arities.contains(&1) && !p.rel.ends_with(".ex") && !p.rel.ends_with(".exs") {
                for r in heex_component_calls(text, &req.name) {
                    if heex_unique && !private {
                        edits.push(r, req.to.clone(), UsageKind::Template);
                    } else {
                        plan.note(
                            &p.rel,
                            text,
                            r.start,
                            "A component call in a template; another module defines a component of this name",
                        );
                    }
                }
            }
            partial.push((p.rel.clone(), p.src.clone(), edits));
            continue;
        };
        // Definitions, and `defdelegate`s from it.
        for d in f.defs.iter().filter(|d| defines(f, d)) {
            edits.push(d.name_range.clone(), req.to.clone(), UsageKind::Definition);
            impl_seen |= d.impl_;
            if let Some(del) = &d.delegate {
                match (&del.as_, &del.as_pair) {
                    // `as: :new` would name itself: drop it (so renaming back is the identity).
                    (Some((n, _)), Some(pair)) if *n == req.to => {
                        edits.push(pair.clone(), "", UsageKind::Delegate);
                    }
                    (Some(_), _) => {}
                    (None, _) => edits.push(
                        del.insert_at..del.insert_at,
                        format!(", as: :{}", req.name),
                        UsageKind::Delegate,
                    ),
                }
            }
        }
        for s in &f.specs {
            if in_m(f, s.module) && arities.contains(&s.arity) {
                edits.push(s.name_range.clone(), req.to.clone(), UsageKind::Spec);
            }
        }
        for c in &f.calls {
            if !arities.contains(&c.arity) {
                continue;
            }
            let kind = if c.capture {
                UsageKind::Capture
            } else {
                UsageKind::Reference
            };
            match &c.remote {
                Some(r) if r == m => edits.push(c.name_range.clone(), req.to.clone(), kind),
                Some(_) => {}
                None => {
                    let ctx = f.module_name(c.module);
                    let resolved = if ctx == Some(m) || imported(f, c, m, &req.name, macro_) {
                        true
                    } else if let Some(x) = ctx {
                        // An import a `use` injects, unless the module has its own.
                        !private
                            && f.modules[c.module.unwrap_or(0) as usize]
                                .uses
                                .iter()
                                .any(|u| via_use.contains(u))
                            && !f.defs.iter().any(|d| {
                                d.name == req.name
                                    && f.module_name(d.module) == Some(x)
                                    && d.defines(c.arity)
                            })
                    } else {
                        false
                    };
                    if !resolved {
                        continue;
                    }
                    if c.in_quote {
                        plan.note(
                            &p.rel,
                            text,
                            c.name_range.start,
                            "A local call inside quote: it is resolved where the macro is used",
                        );
                        continue;
                    }
                    if ctx != Some(m)
                        && let Some(x) = ctx
                    {
                        callers.entry(x.to_owned()).or_default().insert(c.arity);
                    }
                    local_calls = true;
                    edits.push(c.name_range.clone(), req.to.clone(), kind);
                }
            }
        }
        for i in f.imports.iter().filter(|i| i.module == m) {
            for k in i.only.iter().flatten().chain(i.except.iter()) {
                if k.name == req.name && k.arity.is_some_and(|a| arities.contains(&(a as usize))) {
                    edits.push(k.range.clone(), req.to.clone(), UsageKind::ImportList);
                }
            }
        }
        // `defdelegate`s to it from other modules.
        let mut delegate_atoms = Vec::new();
        for d in &f.defs {
            let Some(del) = &d.delegate else { continue };
            if del.to.as_deref() != Some(m) || !arities.contains(&d.arity) || defines(f, d) {
                continue;
            }
            match &del.as_ {
                Some((n, r)) if *n == req.name => {
                    match &del.as_pair {
                        // The delegate's own name: `as:` is no longer needed.
                        Some(pair) if d.name == req.to => {
                            edits.push(pair.clone(), "", UsageKind::Delegate)
                        }
                        _ => edits.push(r.clone(), req.to.clone(), UsageKind::Delegate),
                    }
                    delegate_atoms.push(r.start);
                }
                None if d.name == req.name => edits.push(
                    del.insert_at..del.insert_at,
                    format!(", as: :{}", req.to),
                    UsageKind::Delegate,
                ),
                _ => {}
            }
        }
        // Atoms of the name where M is in view.
        let mentions_m =
            f.refs.iter().any(|r| r.full == m) || f.modules.iter().any(|x| x.full == m);
        if mentions_m {
            for a in &f.atoms {
                if !delegate_atoms.contains(&a.range.start) {
                    plan.note(
                        &p.rel,
                        text,
                        a.range.start,
                        format!(
                            "The atom :{} may name {m}.{} (apply/3, a route's action): check it",
                            req.name, req.name
                        ),
                    );
                }
            }
        }
        // HEEx component calls.
        if arities.contains(&1) {
            for h in &f.heex {
                let ours = match &h.remote {
                    Some(r) => r == m,
                    None => {
                        let ctx = f.module_name(h.module);
                        ctx == Some(m)
                            || f.imports
                                .iter()
                                .any(|i| i.module == m && f.module_name(i.module_ctx) == ctx)
                            || h.module.is_some_and(|x| {
                                f.modules[x as usize]
                                    .uses
                                    .iter()
                                    .any(|u| via_use.contains(u))
                            })
                    }
                };
                if ours {
                    edits.push(h.range.clone(), req.to.clone(), UsageKind::Template);
                }
            }
        }
        if req.text {
            for r in &f.text {
                text_occurrences(req, text, r.clone(), f, &arities, &mut edits);
            }
        }
        partial.push((p.rel.clone(), p.src.clone(), edits));
    }
    for (rel, src, edits) in partial {
        if let Some(fe) = file_edit(&rel, &src, edits, None, &mut plan) {
            plan.files.push(fe);
        }
    }
    // Callers that already have the new name.
    // (A local definition of another arity does not clash with the import.)
    for (x, called) in &callers {
        if let Some((at, defined)) = defines_to.get(x) {
            let both: BTreeSet<usize> = called.intersection(defined).copied().collect();
            if !both.is_empty() {
                plan.conflict(
                    Severity::Error,
                    format!(
                        "{x} calls {}/{} through an import and defines {}/{} itself ({at})",
                        req.name,
                        arities_label(&both),
                        req.to,
                        arities_label(&both)
                    ),
                );
            }
        }
    }
    for &a in &arities {
        if is_kernel(&req.to, a) {
            plan.conflict(
                if local_calls {
                    Severity::Error
                } else {
                    Severity::Warning
                },
                format!(
                    "{}/{a} is imported from Kernel: local calls to it would clash",
                    req.to
                ),
            );
        }
    }
    if impl_seen {
        plan.conflict(
            Severity::Warning,
            format!(
                "{}/{} implements a callback (@impl): the behaviour will no longer find it",
                req.name,
                arities_label(&arities)
            ),
        );
    }
    plan.finish();
    plan.stats.elapsed = t0.elapsed();
    plan
}

fn arities_label(a: &BTreeSet<usize>) -> String {
    let v: Vec<String> = a.iter().map(usize::to_string).collect();
    v.join(",")
}

/// Whether the local call `c` is to `m`'s function through an explicit import.
fn imported(f: &Facts, c: &CallSite, m: &str, callee: &str, macro_: bool) -> bool {
    c.imports.iter().any(|&i| {
        let i: &ImportDecl = &f.imports[i as usize];
        if i.module != m {
            return false;
        }
        let name = |k: &facts::ImportKey| k.arity.is_none_or(|a| a as usize == c.arity);
        let listed = |ks: &[facts::ImportKey], n: &str| ks.iter().any(|k| k.name == n && name(k));
        if listed(&i.except, callee) {
            return false;
        }
        match (&i.only, i.only_kind.as_deref()) {
            (Some(keys), _) => listed(keys, callee),
            (None, Some("functions")) => !macro_,
            (None, Some("macros")) => macro_,
            (None, Some(_)) => false,
            (None, None) => true,
        }
    })
}

/// `<.name` and `</.name` in a template.
fn heex_component_calls(text: &str, name: &str) -> Vec<std::ops::Range<usize>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    for pat in ["<.", "</."] {
        for i in memchr::memmem::find_iter(b, pat.as_bytes()) {
            let s = i + pat.len();
            let e = s + name.len();
            if text[s..].starts_with(name)
                && !b.get(e).is_some_and(|&c| {
                    c.is_ascii_alphanumeric() || c == b'_' || c == b'?' || c == b'!'
                })
            {
                out.push(s..e);
            }
        }
    }
    out.sort_by_key(|r| r.start);
    out
}

/// `Mod.name` anywhere in text; `name/N` in the module's own files.
fn text_occurrences(
    req: &FunctionRename,
    src: &str,
    range: std::ops::Range<usize>,
    f: &Facts,
    arities: &BTreeSet<usize>,
    edits: &mut Edits,
) {
    let b = src.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let qualified = format!("{}.{}", req.module, req.name);
    let hay = &b[range.clone()];
    for i in memchr::memmem::find_iter(hay, qualified.as_bytes()) {
        let s = range.start + i;
        let e = s + qualified.len();
        if s > 0 && (word(b[s - 1]) || b[s - 1] == b'.') {
            continue;
        }
        if b.get(e).is_some_and(|&c| word(c) || c == b'?' || c == b'!') {
            continue;
        }
        let ns = s + req.module.len() + 1;
        edits.push(ns..e, req.to.clone(), UsageKind::Text);
    }
    let own = f.module_name(f.module_at(range.start)) == Some(req.module.as_str());
    if !own {
        return;
    }
    for i in memchr::memmem::find_iter(hay, req.name.as_bytes()) {
        let s = range.start + i;
        let e = s + req.name.len();
        if s > 0 && (word(b[s - 1]) || b[s - 1] == b'.') {
            continue;
        }
        if b.get(e) != Some(&b'/') {
            continue;
        }
        let mut k = e + 1;
        while k < range.end && b[k].is_ascii_digit() {
            k += 1;
        }
        if k == e + 1 || b.get(k).is_some_and(|&c| word(c)) {
            continue;
        }
        let Ok(n) = src[e + 1..k].parse::<usize>() else {
            continue;
        };
        if arities.contains(&n) {
            edits.push(s..e, req.to.clone(), UsageKind::Text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Tree;

    fn rename(m: &str, f: &str, a: usize, to: &str) -> FunctionRename {
        FunctionRename {
            module: m.into(),
            name: f.into(),
            arity: a,
            to: to.into(),
            text: true,
        }
    }

    #[test]
    fn clauses_calls_captures_specs_imports_and_delegates() {
        let t = Tree::new(&[
            (
                "lib/shop/catalog.ex",
                "defmodule Shop.Catalog do\n  @doc \"Lists. See `list/1` and Shop.Catalog.list.\"\n  @spec list(keyword()) :: [term()]\n  def list(opts \\\\ [])\n  def list([]), do: []\n  def list(opts), do: opts |> Enum.map(& &1) |> list()\n  def all, do: &list/1\n  defdelegate find(id), to: Shop.Repo\nend\n",
            ),
            (
                "lib/shop.ex",
                "defmodule Shop do\n  import Shop.Catalog, only: [list: 0]\n  alias Shop.Catalog\n  defdelegate items(opts), to: Catalog, as: :list\n  defdelegate list(opts), to: Shop.Catalog\n  def a, do: {list(), Catalog.list([]), &Catalog.list/0, &list(&1)}\nend\n",
            ),
            (
                "lib/shop_web/router.ex",
                "defmodule ShopWeb.Router do\n  alias Shop.Catalog\n  def r, do: apply(Catalog, :list, [])\nend\n",
            ),
        ]);
        let plan = plan(
            &rename("Shop.Catalog", "list", 1, "products"),
            &t.project(),
            None,
        );
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        assert_eq!(
            &*plan.file("lib/shop/catalog.ex").unwrap().after,
            "defmodule Shop.Catalog do\n  @doc \"Lists. See `products/1` and Shop.Catalog.products.\"\n  @spec products(keyword()) :: [term()]\n  def products(opts \\\\ [])\n  def products([]), do: []\n  def products(opts), do: opts |> Enum.map(& &1) |> products()\n  def all, do: &products/1\n  defdelegate find(id), to: Shop.Repo\nend\n"
        );
        assert_eq!(
            &*plan.file("lib/shop.ex").unwrap().after,
            "defmodule Shop do\n  import Shop.Catalog, only: [products: 0]\n  alias Shop.Catalog\n  defdelegate items(opts), to: Catalog, as: :products\n  defdelegate list(opts), to: Shop.Catalog, as: :products\n  def a, do: {products(), Catalog.products([]), &Catalog.products/0, &list(&1)}\nend\n"
        );
        // The atom is reported, not edited.
        assert!(plan.file("lib/shop_web/router.ex").is_none());
        assert_eq!(plan.notes.len(), 1, "{:?}", plan.notes);
        assert!(plan.notes[0].reason.contains(":list"));
    }

    #[test]
    fn imports_injected_by_use_and_heex_components() {
        let t = Tree::new(&[
            (
                "lib/web.ex",
                "defmodule Web do\n  def html do\n    quote do\n      import Web.Core\n      button(:x)\n    end\n  end\n  defmacro __using__(w), do: apply(__MODULE__, w, [])\nend\n",
            ),
            (
                "lib/web/core.ex",
                "defmodule Web.Core do\n  def button(assigns), do: ~H\"<.icon/>\"\n  def icon(assigns), do: ~H\"<span/>\"\n  def card(assigns), do: ~H\"<.button>x</.button>\"\nend\n",
            ),
            (
                "lib/web/page.ex",
                "defmodule Web.Page do\n  use Web, :html\n  def render(assigns), do: ~H\"<.button>a</.button>\"\n  def b, do: button(%{})\nend\n",
            ),
            (
                "lib/web/page.html.heex",
                "<div><.button>b</.button></div>\n",
            ),
        ]);
        let plan = plan(&rename("Web.Core", "button", 1, "btn"), &t.project(), None);
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        assert_eq!(
            &*plan.file("lib/web/page.ex").unwrap().after,
            "defmodule Web.Page do\n  use Web, :html\n  def render(assigns), do: ~H\"<.btn>a</.btn>\"\n  def b, do: btn(%{})\nend\n"
        );
        assert_eq!(
            &*plan.file("lib/web/page.html.heex").unwrap().after,
            "<div><.btn>b</.btn></div>\n"
        );
        assert!(
            plan.file("lib/web/core.ex")
                .unwrap()
                .after
                .contains("<.btn>x</.btn>"),
        );
        // The call inside the quote is reported.
        assert!(
            plan.notes.iter().any(|n| n.reason.contains("quote")),
            "{:?}",
            plan.notes
        );
        assert!(
            !plan
                .file("lib/web.ex")
                .is_some_and(|f| f.after.contains("btn("))
        );
    }

    #[test]
    fn conflicts() {
        let t = Tree::new(&[(
            "lib/m.ex",
            "defmodule M do\n  @impl true\n  def a(x), do: b(x)\n  def b(x), do: x\nend\n",
        )]);
        let p = t.project();
        assert!(plan(&rename("M", "a", 1, "b"), &p, None).is_blocked());
        assert!(!plan(&rename("M", "b", 1, "send"), &p, None).is_blocked());
        assert!(plan(&rename("M", "b", 1, "hd"), &p, None).is_blocked());
        assert!(plan(&rename("M", "a", 1, "Bad"), &p, None).is_blocked());
        assert!(plan(&rename("M", "zz", 1, "y"), &p, None).is_blocked());
        let w = plan(&rename("M", "a", 1, "c"), &p, None);
        assert!(!w.is_blocked());
        assert!(w.conflicts.iter().any(|c| c.message.contains("@impl")));
    }
}
