//! Rename a module (ADR 0545): every reference however it is written, the `alias`es that
//! name it and the short names they introduce, `defmodule`s nested by name, `__MODULE__.X`,
//! multi-aliases, structs, HEEx `<Alias.component>`, optionally its nested modules, its test
//! module and the text of strings, docs and comments; the file moves to match the new name
//! (`lib/a/b.ex` ↔ `A.B`) when it follows the convention and holds only that module.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use ide_index::SymbolTable;

use crate::facts::{self, Facts, ModRef, Role, Via, Want};
#[cfg(test)]
use crate::plan::FileEdit;
use crate::plan::{Edits, Plan, Severity, UsageKind, file_edit};
use crate::project::{Project, is_elixir};
use crate::syntax::{self, last_segment};

/// What to rename.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleRename {
    /// `Hexpm.Accounts`.
    pub from: String,
    /// `Hexpm.Identity`.
    pub to: String,
    /// Also the modules under it (`Hexpm.Accounts.User` → `Hexpm.Identity.User`).
    pub nested: bool,
    /// Also its test module (`Hexpm.AccountsTest`) and test file.
    pub tests: bool,
    /// Also in strings, docs and comments (the full name only).
    pub text: bool,
    /// Move files to match the new names.
    pub move_files: bool,
}

impl ModuleRename {
    /// A rename with the defaults: nested modules, tests, text and file moves on.
    pub fn new(from: impl Into<String>, to: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            to: to.into(),
            nested: true,
            tests: true,
            text: true,
            move_files: true,
        }
    }

    /// The new name of module `full`, if it is renamed.
    pub fn rename_of(&self, full: &str) -> Option<String> {
        let (f, t) = (self.from.as_str(), self.to.as_str());
        if full == f {
            return Some(t.to_owned());
        }
        if self.nested
            && let Some(rest) = full.strip_prefix(f)
            && rest.starts_with('.')
        {
            return Some(format!("{t}{rest}"));
        }
        if self.tests
            && let Some(rest) = full.strip_prefix(f)
            && rest == "Test"
        {
            return Some(format!("{t}Test"));
        }
        None
    }
}

/// A module the files define, and where.
#[derive(Clone, Debug)]
struct Defined {
    old: String,
    new: String,
    rel: String,
    line: u32,
}

/// One file's share of the plan.
#[derive(Default)]
struct Part {
    plan: Plan,
    defined: Vec<Defined>,
    /// Modules defined here that are not renamed (to check names against).
    others: Vec<(String, String)>,
}

/// `lib/a/b.ex` for `A.B` → the same base with the new name's path, if `rel` follows the
/// convention for `old`.
pub fn conventional_move(rel: &str, old: &str, new: &str) -> Option<String> {
    let (stem, ext) = rel.rsplit_once('.')?;
    let want = syntax::underscore_path(old);
    let base = stem.strip_suffix(&want)?;
    if !(base.is_empty() || base.ends_with('/')) {
        return None;
    }
    let to = format!("{base}{}.{ext}", syntax::underscore_path(new));
    (to != rel).then_some(to)
}

pub(crate) fn plan(req: &ModuleRename, project: &Project, table: Option<&SymbolTable>) -> Plan {
    let t0 = Instant::now();
    let mut plan = Plan {
        title: format!("Rename module {} to {}", req.from, req.to),
        ..Plan::default()
    };
    if !syntax::is_module_name(&req.to) {
        plan.conflict(
            Severity::Error,
            format!("{} is not a valid module name", req.to),
        );
        return plan;
    }
    if req.to == req.from {
        plan.conflict(Severity::Error, "The new name is the current name");
        return plan;
    }
    let needle = last_segment(&req.from).to_owned();
    let matters = |m: &str| {
        req.rename_of(m).is_some()
            || req
                .from
                .strip_prefix(m)
                .is_some_and(|rest| rest.starts_with('.'))
    };
    // First the aliases a `use` brings in (ADR 0541): only a file with a `quote` can
    // define one. Then every file is planned once, with them in scope.
    let (seeds, seed_scan) = project.scan_files(&[needle.as_str()], true, |_, src| {
        memchr::memmem::find(src.text.as_bytes(), b"quote")?;
        let tree = syntax::parse(&src.text)?;
        let f = facts::collect(&tree, &src.text, &Want::default());
        Some(crate::uses::seeds(&f, matters))
    });
    let seeds: Vec<_> = seeds.into_iter().flatten().collect();
    plan.stats.phases.push(("seeds", t0.elapsed()));
    let t1 = Instant::now();
    let found = crate::uses::injections(project, seeds);
    plan.stats.phases.push(("uses", t1.elapsed()));
    let want = Want {
        injected: found.injections,
        ..Default::default()
    };
    // A file can refer to the module by its last segment, or by a short name a `use` brings
    // in (`as:`) when it is a user.
    let shorts: BTreeSet<&str> = want
        .injected
        .values()
        .flatten()
        .map(|i| i.short.as_str())
        .filter(|s| *s != needle)
        .collect();
    let mut needles: Vec<&str> = vec![needle.as_str()];
    needles.extend(shorts.iter().copied());
    let t1 = Instant::now();
    let (parts, scan) = project.scan_files(&needles, false, |rel, src| {
        let b = src.text.as_bytes();
        if memchr::memmem::find(b, needle.as_bytes()).is_none() && !found.users.contains(rel) {
            return None;
        }
        Some(file_part(req, rel, src, &want))
    });
    plan.stats.phases.push(("refs", t1.elapsed()));
    plan.stats.scan = scan;
    plan.stats.scan.read += seed_scan.read + found.scan.read;
    let mut defined: Vec<Defined> = Vec::new();
    let mut others: BTreeMap<String, String> = BTreeMap::new();
    for p in parts {
        plan.files.extend(p.plan.files);
        plan.notes.extend(p.plan.notes);
        plan.conflicts.extend(p.plan.conflicts);
        defined.extend(p.defined);
        for (m, rel) in p.others {
            others.entry(m).or_insert(rel);
        }
    }
    // The module must be the project's own.
    if !defined.iter().any(|d| d.old == req.from) {
        let dep = table.and_then(|t| {
            t.module(&req.from)
                .iter()
                .find(|c| c.is_dependency)
                .map(|c| t.file(c.file).path.display().to_string())
        });
        plan.conflict(
            Severity::Error,
            match dep {
                Some(p) => format!(
                    "{} is defined in a dependency ({p}); dependencies are never edited",
                    req.from
                ),
                None => format!("{} is not defined in this project", req.from),
            },
        );
    }
    // New names must be free.
    let renamed: std::collections::BTreeSet<&str> =
        defined.iter().map(|d| d.old.as_str()).collect();
    for d in &defined {
        let taken_here = others.get(&d.new).cloned();
        let taken_index = table.and_then(|t| {
            t.module(&d.new)
                .first()
                .map(|c| t.file(c.file).path.display().to_string())
        });
        if let Some(at) = taken_here.or(taken_index)
            && !renamed.contains(d.new.as_str())
        {
            plan.conflicts.push(crate::plan::Conflict {
                severity: Severity::Error,
                message: format!("Module {} already exists ({at})", d.new),
                rel: Some(d.rel.clone()),
                line: Some(d.line),
            });
        }
    }
    // Moves must not overwrite anything.
    let leaving: std::collections::BTreeSet<String> = plan
        .files
        .iter()
        .filter(|f| f.moved_to.is_some())
        .map(|f| f.rel.clone())
        .collect();
    let mut targets = std::collections::BTreeSet::new();
    for f in &plan.files {
        if let Some(to) = &f.moved_to
            && ((project.exists(to) && !leaving.contains(to)) || !targets.insert(to.clone()))
        {
            plan.conflicts.push(crate::plan::Conflict {
                severity: Severity::Error,
                message: format!("{to} already exists: {} cannot move there", f.rel),
                rel: Some(f.rel.clone()),
                line: None,
            });
        }
    }
    plan.finish();
    plan.stats.elapsed = t0.elapsed();
    plan
}

fn file_part(req: &ModuleRename, rel: &str, src: &crate::project::Source, want: &Want) -> Part {
    let mut part = Part::default();
    let text = &*src.text;
    let mut edits = Edits::default();
    if !is_elixir(rel) {
        if req.text {
            text_occurrences(req, text, 0..text.len(), &mut edits);
        }
        if let Some(fe) = file_edit(rel, src, edits, None, &mut part.plan) {
            part.plan.files.push(fe);
        }
        return part;
    }
    let Some(tree) = syntax::parse(text) else {
        return part;
    };
    let facts = facts::collect(&tree, text, want);
    for r in &facts.refs {
        match rewrite(req, r, &facts) {
            Ok(Some(new)) if new != r.written => {
                let kind = if r.heex {
                    UsageKind::Template
                } else {
                    match r.role {
                        Role::DefName(_) => UsageKind::Definition,
                        Role::AliasTarget(_) | Role::MultiPrefix | Role::MultiElem(_) => {
                            UsageKind::Directive
                        }
                        Role::Plain => UsageKind::Reference,
                    }
                };
                edits.push(r.range.clone(), new, kind);
            }
            Ok(_) => {}
            Err(Rewrite::Split(new_full)) => {
                split_multi_alias(r, &new_full, &facts, text, &mut edits)
            }
            Err(Rewrite::Conflict(msg)) => {
                part.plan
                    .conflict_at(Severity::Error, msg, rel, text, r.range.start)
            }
        }
    }
    // A renamed alias may now introduce a name another alias already has.
    for (i, d) in facts.aliases.iter().enumerate() {
        let Some(dn) = req.rename_of(&d.full) else {
            continue;
        };
        if d.has_as {
            continue;
        }
        let short = last_segment(&dn);
        if short == d.short {
            continue;
        }
        let clash = facts.aliases.iter().enumerate().any(|(j, e)| {
            j != i
                && e.module == d.module
                && e.short == short
                && req.rename_of(&e.full).unwrap_or_else(|| e.full.clone()) != dn
        });
        if clash {
            part.plan.conflict_at(
                Severity::Error,
                format!(
                    "{short} is already an alias here: the renamed alias of {} would clash with it",
                    d.full
                ),
                rel,
                text,
                d.stmt.start,
            );
        }
    }
    if req.text {
        for r in &facts.text {
            text_occurrences(req, text, r.clone(), &mut edits);
        }
    }
    // Definitions, and the move.
    let top: Vec<&facts::ModDef> = facts
        .modules
        .iter()
        .filter(|m| m.parent.is_none())
        .collect();
    let mut moved_to = None;
    for m in &facts.modules {
        let line = syntax::line_col(text, m.name.start).0;
        match req.rename_of(&m.full) {
            Some(new) => {
                if req.move_files && m.parent.is_none() && top.len() == 1 {
                    moved_to = conventional_move(rel, &m.full, &new);
                }
                part.defined.push(Defined {
                    old: m.full.clone(),
                    new,
                    rel: rel.to_owned(),
                    line,
                });
            }
            None => part.others.push((m.full.clone(), rel.to_owned())),
        }
    }
    if req.move_files
        && moved_to.is_none()
        && top.len() > 1
        && let Some(m) = top.iter().find(|m| req.rename_of(&m.full).is_some())
    {
        part.plan.note(
            rel,
            text,
            m.name.start,
            "The file defines several modules, so it is not moved",
        );
    }
    if let Some(fe) = file_edit(rel, src, edits, moved_to, &mut part.plan) {
        part.plan.files.push(fe);
    }
    part
}

enum Rewrite {
    /// A multi-alias element that leaves its prefix: split it into its own `alias`.
    Split(String),
    Conflict(String),
}

/// The new text of a reference, if it changes.
fn rewrite(req: &ModuleRename, r: &ModRef, facts: &Facts) -> Result<Option<String>, Rewrite> {
    let full = r.full.as_str();
    let new_full = req.rename_of(full);
    // Written in full although an alias could resolve it (`alias Aaa` then `Aaa.Item`):
    // keep it in full, so renaming back gives the same text.
    let literal = matches!(r.via, Via::Alias { .. })
        && r.written.strip_prefix("Elixir.").unwrap_or(&r.written) == full;
    let in_full = || {
        new_full.clone().map(|n| {
            if r.written.starts_with("Elixir.") {
                format!("Elixir.{n}")
            } else {
                n
            }
        })
    };
    match r.via {
        Via::Literal => Ok(in_full()),
        _ if literal => Ok(in_full()),
        Via::Alias { decl, short_len } => {
            let d = &facts.aliases[decl as usize];
            let fnew = new_full.unwrap_or_else(|| full.to_owned());
            match req.rename_of(&d.full) {
                Some(dn) => {
                    let short = if d.has_as {
                        d.short.clone()
                    } else {
                        last_segment(&dn).to_owned()
                    };
                    Ok(Some(relative(&fnew, &dn, &short)))
                }
                None if fnew != full => Ok(Some(relative(&fnew, &d.full, &r.written[..short_len]))),
                None => Ok(None),
            }
        }
        Via::Nested { parent } => {
            let p = &facts.modules[parent as usize].full;
            let pn = req.rename_of(p).unwrap_or_else(|| p.clone());
            let fnew = new_full.unwrap_or_else(|| full.to_owned());
            match fnew
                .strip_prefix(pn.as_str())
                .and_then(|x| x.strip_prefix('.'))
            {
                Some(rel) => Ok(Some(rel.to_owned())),
                None => Err(Rewrite::Conflict(format!(
                    "{full} is defined inside {p}: renaming it to {fnew} would move it out; \
                     move the module out of {p} first"
                ))),
            }
        }
        Via::Dunder { module } => {
            let c = &facts.modules[module as usize].full;
            let cn = req.rename_of(c).unwrap_or_else(|| c.clone());
            let fnew = new_full.unwrap_or_else(|| full.to_owned());
            if fnew == full && cn == *c {
                return Ok(None);
            }
            Ok(Some(
                match fnew
                    .strip_prefix(cn.as_str())
                    .and_then(|x| x.strip_prefix('.'))
                {
                    Some(rest) => format!("__MODULE__.{rest}"),
                    None => fnew,
                },
            ))
        }
        Via::Elem { prefix_len } => {
            let p = &full[..prefix_len];
            let pn = req.rename_of(p).unwrap_or_else(|| p.to_owned());
            let fnew = new_full.unwrap_or_else(|| full.to_owned());
            match fnew
                .strip_prefix(pn.as_str())
                .and_then(|x| x.strip_prefix('.'))
            {
                Some(rel) => Ok(Some(rel.to_owned())),
                None => Err(Rewrite::Split(fnew)),
            }
        }
    }
}

/// `full` written through an alias `short` of `target`.
fn relative(full: &str, target: &str, short: &str) -> String {
    if full == target {
        return short.to_owned();
    }
    match full.strip_prefix(target).filter(|r| r.starts_with('.')) {
        Some(rest) => format!("{short}{rest}"),
        None => full.to_owned(),
    }
}

/// `alias P.{A, B}` with `P.A` renamed out of `P`: `alias P.{B}` and a new `alias X.A`.
fn split_multi_alias(r: &ModRef, new_full: &str, facts: &Facts, src: &str, edits: &mut Edits) {
    let Role::MultiElem(decl) = r.role else {
        return;
    };
    let stmt = facts.aliases[decl as usize].stmt.clone();
    let siblings = facts
        .refs
        .iter()
        .filter(|x| matches!(x.role, Role::MultiElem(d) if facts.aliases[d as usize].stmt == stmt))
        .count();
    let indent = syntax::indent_of(src, stmt.start).to_owned();
    if siblings <= 1 {
        edits.push(stmt, format!("alias {new_full}"), UsageKind::Directive);
        return;
    }
    // Remove the element with its comma.
    let b = src.as_bytes();
    let mut end = r.range.end;
    let mut j = end;
    while j < stmt.end && b[j].is_ascii_whitespace() {
        j += 1;
    }
    let range = if j < stmt.end && b[j] == b',' {
        j += 1;
        while j < stmt.end && b[j].is_ascii_whitespace() {
            j += 1;
        }
        end = j;
        r.range.start..end
    } else {
        let mut s = r.range.start;
        while s > stmt.start && b[s - 1].is_ascii_whitespace() {
            s -= 1;
        }
        if s > stmt.start && b[s - 1] == b',' {
            s -= 1;
        }
        s..end
    };
    edits.push(range, "", UsageKind::Directive);
    edits.push(
        stmt.end..stmt.end,
        format!("\n{indent}alias {new_full}"),
        UsageKind::Directive,
    );
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Occurrences of the renamed names in `range` of plain text.
fn text_occurrences(
    req: &ModuleRename,
    src: &str,
    range: std::ops::Range<usize>,
    edits: &mut Edits,
) {
    let b = src.as_bytes();
    let hay = &b[range.clone()];
    let from = req.from.as_bytes();
    for i in memchr::memmem::find_iter(hay, from) {
        let s = range.start + i;
        let e = s + from.len();
        // The name starts here: not in the middle of another (`XFoo`, `a.Foo`), except
        // `Elixir.Foo`.
        if s > 0 {
            let p = b[s - 1];
            if word(p) {
                continue;
            }
            if p == b'.' && !src[..s - 1].ends_with("Elixir") {
                continue;
            }
        }
        let next = b.get(e).copied();
        let (new, len) = match next {
            Some(c) if word(c) => {
                // `FooTest` (the test module), else another name.
                if req.tests
                    && src[e..].starts_with("Test")
                    && !b.get(e + 4).is_some_and(|&c| word(c))
                {
                    (format!("{}Test", req.to), from.len() + 4)
                } else {
                    continue;
                }
            }
            Some(b'.') if b.get(e + 1).is_some_and(u8::is_ascii_uppercase) && !req.nested => {
                continue;
            }
            _ => (req.to.clone(), from.len()),
        };
        if s + len > range.end {
            continue;
        }
        edits.push(s..s + len, new, UsageKind::Text);
    }
}

/// The preview's file list keeps moved files under their old path; the new path is
/// `moved_to`. Exposed for tests.
#[cfg(test)]
pub(crate) fn moved(plan: &Plan) -> Vec<(&str, &str)> {
    plan.files
        .iter()
        .filter_map(|f: &FileEdit| f.moved_to.as_deref().map(|t| (f.rel.as_str(), t)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Tree;

    #[test]
    fn conventional_paths() {
        assert_eq!(
            conventional_move("lib/hexpm/accounts.ex", "Hexpm.Accounts", "Hexpm.Identity"),
            Some("lib/hexpm/identity.ex".to_owned())
        );
        assert_eq!(
            conventional_move(
                "apps/ledger/lib/ledger/entry.ex",
                "Ledger.Entry",
                "Ledger.Posting"
            ),
            Some("apps/ledger/lib/ledger/posting.ex".to_owned())
        );
        assert_eq!(
            conventional_move(
                "test/hexpm/accounts_test.exs",
                "Hexpm.AccountsTest",
                "Hexpm.IdentityTest"
            ),
            Some("test/hexpm/identity_test.exs".to_owned())
        );
        assert_eq!(
            conventional_move("lib/other.ex", "Hexpm.Accounts", "X"),
            None
        );
        assert_eq!(conventional_move("lib/xaccounts.ex", "Accounts", "X"), None);
    }

    #[test]
    fn every_reference_form() {
        let t = Tree::new(&[
            (
                "lib/shop/catalog.ex",
                "defmodule Shop.Catalog do\n  @moduledoc \"The `Shop.Catalog` context.\"\n  alias __MODULE__.Product\n  def list, do: [%Product{}, %__MODULE__.Product{}]\nend\n",
            ),
            (
                "lib/shop/catalog/product.ex",
                "defmodule Shop.Catalog.Product do\n  defstruct [:id]\nend\n",
            ),
            (
                "lib/shop_web/page.ex",
                "defmodule ShopWeb.Page do\n  alias Shop.Catalog\n  alias Shop.{Catalog.Product, Repo}\n  import Shop.Catalog, only: [list: 0]\n  @behaviour Shop.Catalog\n  def a, do: {Catalog.list(), Shop.Catalog.list(), %Product{}, Catalog.Product}\nend\n",
            ),
            (
                "test/shop/catalog_test.exs",
                "defmodule Shop.CatalogTest do\n  use ExUnit.Case\n  alias Shop.Catalog, as: C\n  test \"x\", do: C.list()\nend\n",
            ),
        ]);
        let p = t.project();
        let plan = plan(&ModuleRename::new("Shop.Catalog", "Shop.Store"), &p, None);
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        assert_eq!(
            moved(&plan),
            [
                ("lib/shop/catalog.ex", "lib/shop/store.ex"),
                ("lib/shop/catalog/product.ex", "lib/shop/store/product.ex"),
                ("test/shop/catalog_test.exs", "test/shop/store_test.exs"),
            ]
        );
        let page = plan.file("lib/shop_web/page.ex").unwrap();
        assert_eq!(
            &*page.after,
            "defmodule ShopWeb.Page do\n  alias Shop.Store\n  alias Shop.{Store.Product, Repo}\n  import Shop.Store, only: [list: 0]\n  @behaviour Shop.Store\n  def a, do: {Store.list(), Shop.Store.list(), %Product{}, Store.Product}\nend\n"
        );
        let cat = plan.file("lib/shop/catalog.ex").unwrap();
        assert_eq!(
            &*cat.after,
            "defmodule Shop.Store do\n  @moduledoc \"The `Shop.Store` context.\"\n  alias __MODULE__.Product\n  def list, do: [%Product{}, %__MODULE__.Product{}]\nend\n"
        );
        let test = plan.file("test/shop/catalog_test.exs").unwrap();
        assert_eq!(
            &*test.after,
            "defmodule Shop.StoreTest do\n  use ExUnit.Case\n  alias Shop.Store, as: C\n  test \"x\", do: C.list()\nend\n"
        );
    }

    #[test]
    fn leaving_a_namespace_and_conflicts() {
        let t = Tree::new(&[
            (
                "lib/a.ex",
                "defmodule A do\n  defmodule Inner do\n  end\n  alias A.{Inner, B}\n  def f, do: Inner\nend\n",
            ),
            ("lib/a/b.ex", "defmodule A.B do\nend\n"),
            ("lib/c.ex", "defmodule C do\nend\n"),
        ]);
        let p = t.project();
        // A.B → C.B: the multi-alias element is split out.
        let plan = plan(&ModuleRename::new("A.B", "C.B"), &p, None);
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        assert_eq!(
            &*plan.file("lib/a.ex").unwrap().after,
            "defmodule A do\n  defmodule Inner do\n  end\n  alias A.{Inner}\n  alias C.B\n  def f, do: Inner\nend\n"
        );
        // A nested module cannot leave its parent by a rename.
        let plan2 = super::plan(&ModuleRename::new("A.Inner", "C.Inner"), &p, None);
        assert!(plan2.is_blocked());
        // The name is taken.
        let plan3 = super::plan(&ModuleRename::new("A.B", "C"), &p, None);
        assert!(
            plan3
                .conflicts
                .iter()
                .any(|c| c.message.contains("already exists"))
        );
        // Not in the project.
        let plan4 = super::plan(&ModuleRename::new("Phoenix", "P"), &p, None);
        assert!(plan4.is_blocked());
    }

    #[test]
    fn a_short_name_clash_is_a_conflict() {
        let t = Tree::new(&[
            ("lib/x/a.ex", "defmodule X.A do\nend\n"),
            ("lib/y/b.ex", "defmodule Y.B do\nend\n"),
            (
                "lib/u.ex",
                "defmodule U do\n  alias X.A\n  alias Y.B\n  def f, do: {A, B}\nend\n",
            ),
        ]);
        let plan = plan(&ModuleRename::new("X.A", "X.B"), &t.project(), None);
        assert!(plan.is_blocked(), "{:?}", plan.conflicts);
    }
}
