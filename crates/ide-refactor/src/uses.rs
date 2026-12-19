//! Aliases a `use` brings in (ADR 0541). Phoenix projects alias their contexts once, in a
//! module's `__using__` quote (`use Hexpm.Shared`), or in a quote another quote `use`s
//! (`use HexpmWeb, :controller` → `use Hexpm.Shared`); every controller then writes
//! `Organizations.get(…)` with no `alias` of its own. A rename must see those references.
//!
//! From the aliases written inside quotes that matter to the rename (the seeds), this finds
//! every module that injects them, directly or through a `use` in its own quote, and the
//! files that `use` one of those modules. The caller then collects those files' facts with
//! the injections ([`Want::injected`]): after `use P`, P's aliases are in scope.
//!
//! Which quote a `use P, :which` expands is not followed: all of P's quotes count. A
//! `use` written through an alias of P is not found (the scan looks for P's full name).

use std::collections::{BTreeMap, BTreeSet};

use crate::facts::{self, Injected, Want};
use crate::project::{Project, ScanStats};
use crate::syntax;

/// Provider module → what its `use` brings in (aliases, or `()` for "imports M").
pub(crate) type Injections<T> = BTreeMap<String, Vec<T>>;

/// What [`injections`] found.
#[derive(Debug)]
pub(crate) struct Found<T> {
    pub injections: Injections<T>,
    /// Files that may `use` a provider (they contain `use P`; facts tell for sure).
    pub users: BTreeSet<String>,
    pub scan: ScanStats,
}

impl<T> Default for Found<T> {
    fn default() -> Self {
        Found {
            injections: BTreeMap::new(),
            users: BTreeSet::new(),
            scan: ScanStats::default(),
        }
    }
}

/// The modules injecting the `seeds` (provider module, what its quote brings in: an alias,
/// an import), directly or through a `use` in their own quote, and the files using them.
pub(crate) fn injections<T: Clone + PartialEq>(
    project: &Project,
    seeds: Vec<(String, T)>,
) -> Found<T> {
    let mut inj: Injections<T> = BTreeMap::new();
    for (m, i) in seeds {
        let v = inj.entry(m).or_default();
        if !v.contains(&i) {
            v.push(i);
        }
    }
    let mut found = Found::default();
    if inj.is_empty() {
        return found;
    }
    let mut scanned: BTreeSet<String> = BTreeSet::new();
    // Each round looks for the providers found in the last one; nesting is shallow in
    // practice (two levels in hexpm).
    for _ in 0..8 {
        let new: Vec<String> = inj
            .keys()
            .filter(|k| !scanned.contains(*k))
            .cloned()
            .collect();
        if new.is_empty() {
            break;
        }
        scanned.extend(new.iter().cloned());
        // `use P` textually: a user, or (with a `quote`) maybe a provider passing P on.
        // Only the latter are parsed here; users are planned by the caller.
        let pats: Vec<String> = new.iter().map(|p| format!("use {p}")).collect();
        let needles: Vec<&str> = pats.iter().map(String::as_str).collect();
        type Mods = Option<Vec<(String, Vec<String>)>>;
        let (files, st) = project.scan_files(&needles, true, |rel, src| {
            let mods: Mods = memchr::memmem::find(src.text.as_bytes(), b"quote").and_then(|_| {
                let tree = syntax::parse(&src.text)?;
                let f = facts::collect(&tree, &src.text, &Want::default());
                Some(
                    f.modules
                        .into_iter()
                        .filter(|m| !m.quote_uses.is_empty())
                        .map(|m| (m.full, m.quote_uses))
                        .collect(),
                )
            });
            Some((rel.to_owned(), mods))
        });
        found.scan.files = st.files;
        found.scan.read += st.read;
        found.scan.matched += st.matched;
        for (rel, mods) in files {
            found.users.insert(rel);
            for (m, quote_uses) in mods.into_iter().flatten() {
                let passed: Vec<T> = quote_uses
                    .iter()
                    .filter_map(|u| inj.get(u))
                    .flatten()
                    .cloned()
                    .collect();
                if passed.is_empty() {
                    continue;
                }
                let v = inj.entry(m).or_default();
                for i in passed {
                    if !v.contains(&i) {
                        v.push(i);
                    }
                }
            }
        }
    }
    found.injections = inj;
    found
}

/// The aliases written inside a quote of `f` whose target `matters`.
pub(crate) fn seeds(f: &facts::Facts, matters: impl Fn(&str) -> bool) -> Vec<(String, Injected)> {
    f.aliases
        .iter()
        .filter(|a| a.in_quote && !a.injected && matters(&a.full))
        .filter_map(|a| {
            Some((
                f.module_name(a.module)?.to_owned(),
                Injected {
                    short: a.short.clone(),
                    full: a.full.clone(),
                    has_as: a.has_as,
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Tree;

    #[test]
    fn aliases_pass_through_nested_uses() {
        let t = Tree::new(&[
            (
                "lib/shared.ex",
                "defmodule App.Shared do\n  defmacro __using__(_) do\n    quote do\n      alias App.{Accounts.Teams, Other}\n      alias App.Billing, as: Money\n    end\n  end\nend\n",
            ),
            (
                "lib/web.ex",
                "defmodule AppWeb do\n  def controller do\n    quote do\n      use App.Shared\n    end\n  end\n  defmacro __using__(w), do: apply(__MODULE__, w, [])\nend\n",
            ),
            (
                "lib/c.ex",
                "defmodule AppWeb.C do\n  use AppWeb, :controller\n  def f, do: Teams.get()\nend\n",
            ),
            ("lib/d.ex", "defmodule App.D do\n  use App.Shared\nend\n"),
            (
                "lib/e.ex",
                "defmodule App.E do\n  def f, do: Teams.get()\nend\n",
            ),
        ]);
        let p = t.project();
        let src = p.read("lib/shared.ex").unwrap();
        let tree = syntax::parse(&src.text).unwrap();
        let f = facts::collect(&tree, &src.text, &Want::default());
        let s = seeds(&f, |m| m == "App.Accounts.Teams" || m == "App.Billing");
        assert_eq!(s.len(), 2);
        let found = injections(&p, s);
        assert_eq!(
            found.injections.keys().collect::<Vec<_>>(),
            ["App.Shared", "AppWeb"]
        );
        // Candidates by text (`use P`); the quote in lib/web.ex is told apart by its facts.
        assert_eq!(
            found.users.iter().collect::<Vec<_>>(),
            ["lib/c.ex", "lib/d.ex", "lib/web.ex"]
        );
        // In the user, `Teams` now resolves.
        let src = p.read("lib/c.ex").unwrap();
        let tree = syntax::parse(&src.text).unwrap();
        let want = Want {
            injected: found.injections,
            ..Default::default()
        };
        let f = facts::collect(&tree, &src.text, &want);
        assert!(f.refs.iter().any(|r| r.full == "App.Accounts.Teams"));
    }

    #[test]
    fn renames_follow_aliases_a_use_brings_in() {
        let t = Tree::new(&[
            (
                "lib/app/accounts/teams.ex",
                "defmodule App.Accounts.Teams do\n  def get, do: :ok\nend\n",
            ),
            (
                "lib/shared.ex",
                "defmodule App.Shared do\n  defmacro __using__(_) do\n    quote do\n      alias App.{Accounts.Teams, Other}\n    end\n  end\nend\n",
            ),
            (
                "lib/web.ex",
                "defmodule AppWeb do\n  def controller do\n    quote do\n      use App.Shared\n    end\n  end\nend\n",
            ),
            (
                "lib/c.ex",
                "defmodule AppWeb.C do\n  use AppWeb, :controller\n  def f, do: Teams.get()\nend\n",
            ),
            (
                "lib/e.ex",
                "defmodule App.E do\n  def f, do: Teams.get()\nend\n",
            ),
        ]);
        let p = t.project();
        let req = crate::Request::RenameModule(crate::ModuleRename::new(
            "App.Accounts.Teams",
            "App.Accounts.Squads",
        ));
        let plan = crate::plan(&req, &p, None);
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        let after = |rel: &str| String::from_utf8(plan.file(rel).unwrap().after_bytes()).unwrap();
        assert!(after("lib/shared.ex").contains("alias App.{Accounts.Squads, Other}"));
        assert!(after("lib/c.ex").contains("Squads.get()"));
        // No `use`: `Teams` there is another module.
        assert!(plan.file("lib/e.ex").is_none());
        let req = crate::Request::RenameFunction(crate::FunctionRename {
            module: "App.Accounts.Teams".into(),
            name: "get".into(),
            arity: 0,
            to: "fetch".into(),
            text: false,
        });
        let plan = crate::plan(&req, &p, None);
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        let after = |rel: &str| String::from_utf8(plan.file(rel).unwrap().after_bytes()).unwrap();
        assert!(after("lib/c.ex").contains("Teams.fetch()"));
        assert!(plan.file("lib/e.ex").is_none());
    }
}
