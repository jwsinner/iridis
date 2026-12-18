//! `mix.lock` read as text (never evaluated, so safe in untrusted projects) and the
//! installed status of a package across a project's `mix.exs` files (PK-01, PK-03).
//!
//! The lock is the Elixir map Mix writes with `inspect/2`
//! (`"jason": {:hex, :jason, "1.4.4", "…", [:mix], [deps…], "hexpm", "…"}`); a small
//! reader for literal terms parses it. An entry that does not parse is counted in
//! [`MixLock::skipped`], not guessed. The parser lives in the `ide-mixlock` crate
//! (ADR 0261) and is re-exported here unchanged.

use std::collections::BTreeSet;
use std::path::PathBuf;

use ide_mix::ProjectModel;

pub use ide_mixlock::{LockDep, LockEntry, MixLock, Source};

use crate::planner::{DepEntry, DepsAnalysis, Target, analyze, targets};

/// A package's status in a project (the search list's "Installed / Add").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstalledStatus {
    /// Neither declared nor locked.
    NotInstalled,
    /// Declared directly by at least one `mix.exs`; `locked` when the lock has it.
    Direct {
        /// The locked version, if fetched.
        locked: Option<String>,
    },
    /// Only in the lock: a dependency of a dependency.
    Transitive {
        /// The locked version.
        version: String,
    },
}

/// A declaration of a package in one of the project's `mix.exs` files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// Index into [`ProjectDeps::targets`].
    pub target: usize,
    /// The element.
    pub entry: DepEntry,
}

/// Every target `mix.exs` analysed plus the lock: the source of installed status.
#[derive(Clone, Debug)]
pub struct ProjectDeps {
    /// Targets and their analyses (failed reads have `None`).
    pub targets: Vec<(Target, Option<DepsAnalysis>)>,
    /// The lock.
    pub lock: MixLock,
    /// The lock file read.
    pub lock_path: PathBuf,
}

impl ProjectDeps {
    /// Reads the project's `mix.exs` files and `mix.lock` (the probe's `lockfile` when the
    /// model is probed, else `<root>/mix.lock`). Text only; ~0.1 ms per `mix.exs`.
    pub fn load(model: &ProjectModel) -> Self {
        let lock_path = model
            .probe
            .as_ref()
            .map_or_else(|| model.root.join("mix.lock"), |p| p.lockfile.clone());
        let lock = MixLock::read(&lock_path).unwrap_or_default();
        let targets = targets(model)
            .into_iter()
            .map(|t| {
                let a = std::fs::read_to_string(&t.mix_exs)
                    .ok()
                    .map(|s| analyze(s.strip_prefix('\u{feff}').unwrap_or(&s)));
                (t, a)
            })
            .collect();
        Self {
            targets,
            lock,
            lock_path,
        }
    }

    /// Declarations of `package` across the targets.
    pub fn declarations(&self, package: &str) -> Vec<Declaration> {
        let mut out = Vec::new();
        for (i, (_, a)) in self.targets.iter().enumerate() {
            if let Some(a) = a {
                out.extend(a.declarations(package).map(|e| Declaration {
                    target: i,
                    entry: e.clone(),
                }));
            }
        }
        out
    }

    /// The status of `package`.
    pub fn status(&self, package: &str) -> InstalledStatus {
        installed_status(package, !self.declarations(package).is_empty(), &self.lock)
    }
}

/// What removing one declaration does to the lock (C-15, "still required"), predicted from
/// every target's declarations and the lock's dependency graph before Mix runs. The real
/// change is the `mix deps.unlock --unused` lock diff, shown afterwards.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemovalEffect {
    /// The dependency's app name (the lock key).
    pub app: String,
    /// Other targets (indices into [`ProjectDeps::targets`]) that declare it too.
    pub declared_elsewhere: Vec<usize>,
    /// Locked dependencies, still needed after the removal, that require it (non-optional
    /// edges), by app name, sorted.
    pub required_by: Vec<String>,
    /// Lock entries expected to leave `mix.lock`: the dependency itself unless it is still
    /// needed, and the dependencies only it needed. Sorted.
    pub leaves_lock: Vec<String>,
}

impl RemovalEffect {
    /// True when the dependency stays in `mix.lock` (declared elsewhere, or a transitive
    /// dependency of something still needed).
    pub fn stays_locked(&self) -> bool {
        !self.declared_elsewhere.is_empty() || !self.required_by.is_empty()
    }
}

impl ProjectDeps {
    /// The predicted lock effect of removing the declaration of `name` (app or Hex package)
    /// from target `target` (ADR 0441). Optional edges keep nothing on their own, as in Mix.
    pub fn removal_effect(&self, target: usize, name: &str) -> RemovalEffect {
        let declares = |e: &DepEntry| e.package() == Some(name) || e.name.as_deref() == Some(name);
        let app = self
            .targets
            .get(target)
            .and_then(|(_, a)| a.as_ref())
            .and_then(|a| a.entries.iter().find(|e| declares(e)))
            .and_then(|e| e.name.clone())
            .unwrap_or_else(|| name.to_owned());
        let mut before = BTreeSet::new();
        let mut after = BTreeSet::new();
        let mut elsewhere = Vec::new();
        for (i, (_, a)) in self.targets.iter().enumerate() {
            let Some(a) = a else { continue };
            for e in &a.entries {
                let Some(n) = e.name.as_deref() else { continue };
                before.insert(n.to_owned());
                if i == target && declares(e) {
                    continue;
                }
                if n == app && !elsewhere.contains(&i) {
                    elsewhere.push(i);
                }
                after.insert(n.to_owned());
            }
        }
        let before = self.reachable(before);
        let after = self.reachable(after);
        let required_by = after
            .iter()
            .filter_map(|a| self.lock.get(a))
            .filter(|e| e.deps.iter().any(|d| d.app == app && !d.optional))
            .map(|e| e.app.clone())
            .collect();
        let leaves_lock = before
            .difference(&after)
            .filter(|a| self.lock.get(a).is_some())
            .cloned()
            .collect();
        RemovalEffect {
            app,
            declared_elsewhere: elsewhere,
            required_by,
            leaves_lock,
        }
    }

    /// `roots` and everything the lock says they need (non-optional edges).
    fn reachable(&self, roots: BTreeSet<String>) -> BTreeSet<String> {
        let mut seen = roots.clone();
        let mut stack: Vec<String> = roots.into_iter().collect();
        while let Some(a) = stack.pop() {
            let Some(e) = self.lock.get(&a) else { continue };
            for d in e.deps.iter().filter(|d| !d.optional) {
                if seen.insert(d.app.clone()) {
                    stack.push(d.app.clone());
                }
            }
        }
        seen
    }
}

/// Status of `package` given whether a `mix.exs` declares it and the lock.
pub fn installed_status(package: &str, declared: bool, lock: &MixLock) -> InstalledStatus {
    let locked = lock
        .by_package(package)
        .and_then(|e| e.version().map(str::to_owned));
    match (declared, locked) {
        (true, locked) => InstalledStatus::Direct { locked },
        (false, Some(version)) => InstalledStatus::Transitive { version },
        (false, None) => InstalledStatus::NotInstalled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"%{
  "bandit": {:hex, :bandit, "1.16.0", "09cd", [:mix], [{:hpax, "~> 1.1", [hex: :hpax, repo: "hexpm", optional: false]}, {:plug, "~> 1.18", [hex: :plug, repo: "hexpm", optional: false]}], "hexpm", "e825"},
  "eini": {:hex, :eini_beam, "2.2.5", "aa", [:rebar3], [], "hexpm", "bb"},
  "finch": {:git, "https://github.com/sneako/finch.git", "79885b6", [ref: "79885b6", depth: 1]},
  "old": {:hex, :old, "0.1.0", "cc", [:mix], [{:decimal, "~> 1.0", [hex: :decimal, optional: true]}], "hexpm"},
  "broken": {:hex, :broken},
}
"#;

    fn deps_with(targets: &[&str], lock: &str) -> ProjectDeps {
        let targets = targets
            .iter()
            .map(|t| {
                let text = format!(
                    "defmodule X.MixProject do\n  use Mix.Project\n  def project, do: [app: :x, deps: [{t}]]\nend\n"
                );
                (
                    Target {
                        kind: crate::planner::TargetKind::Project,
                        app: None,
                        mix_exs: PathBuf::from("mix.exs"),
                        note: None,
                    },
                    Some(analyze(&text)),
                )
            })
            .collect();
        ProjectDeps {
            targets,
            lock: MixLock::parse(lock),
            lock_path: PathBuf::from("mix.lock"),
        }
    }

    const GRAPH: &str = r#"%{
  "bandit": {:hex, :bandit, "1.16.0", "a", [:mix], [{:hpax, "~> 1.1", [hex: :hpax, repo: "hexpm", optional: false]}, {:plug, "~> 1.18", [hex: :plug, repo: "hexpm", optional: false]}, {:telemetry, "~> 1.0", [hex: :telemetry, repo: "hexpm", optional: false]}], "hexpm", "b"},
  "hpax": {:hex, :hpax, "1.0.0", "a", [:mix], [], "hexpm", "b"},
  "jason": {:hex, :jason, "1.4.4", "a", [:mix], [{:decimal, "~> 2.0", [hex: :decimal, repo: "hexpm", optional: true]}], "hexpm", "b"},
  "decimal": {:hex, :decimal, "2.1.1", "a", [:mix], [], "hexpm", "b"},
  "plug": {:hex, :plug, "1.18.0", "a", [:mix], [{:mime, "~> 2.0", [hex: :mime, repo: "hexpm", optional: false]}, {:telemetry, "~> 1.0", [hex: :telemetry, repo: "hexpm", optional: false]}], "hexpm", "b"},
  "mime": {:hex, :mime, "2.0.6", "a", [:mix], [], "hexpm", "b"},
  "telemetry": {:hex, :telemetry, "1.3.0", "a", [:rebar3], [], "hexpm", "b"},
}
"#;

    #[test]
    fn removal_effect_follows_the_lock_graph() {
        // plug is needed by bandit: it stays; nothing leaves the lock.
        let d = deps_with(
            &[r#"{:bandit, "~> 1.0"}, {:plug, "~> 1.18"}, {:decimal, "~> 2.0"}"#],
            GRAPH,
        );
        let e = d.removal_effect(0, "plug");
        assert_eq!(e.app, "plug");
        assert_eq!(e.required_by, ["bandit"]);
        assert!(e.stays_locked());
        assert!(e.leaves_lock.is_empty(), "{e:?}");
        // bandit: it and hpax leave; plug, mime, telemetry stay (plug is declared).
        let e = d.removal_effect(0, "bandit");
        assert!(!e.stays_locked());
        assert_eq!(e.leaves_lock, ["bandit", "hpax"]);
        // An optional edge keeps nothing: jason's optional decimal is declared directly,
        // so removing decimal drops it.
        let d = deps_with(&[r#"{:jason, "~> 1.4"}, {:decimal, "~> 2.0"}"#], GRAPH);
        let e = d.removal_effect(0, "decimal");
        assert!(e.required_by.is_empty());
        assert_eq!(e.leaves_lock, ["decimal"]);
        // Declared by another umbrella app: stays.
        let d = deps_with(
            &[
                r#"{:jason, "~> 1.4"}"#,
                r#"{:jason, "~> 1.4"}, {:plug, "~> 1.0"}"#,
            ],
            GRAPH,
        );
        let e = d.removal_effect(0, "jason");
        assert_eq!(e.declared_elsewhere, [1]);
        assert!(e.stays_locked() && e.leaves_lock.is_empty());
        // Removing plug from the second leaves its own deps behind.
        let e = d.removal_effect(1, "plug");
        assert_eq!(e.leaves_lock, ["mime", "plug", "telemetry"]);
    }

    #[test]
    fn status() {
        let l = MixLock::parse(LOCK);
        assert_eq!(
            installed_status("bandit", true, &l),
            InstalledStatus::Direct {
                locked: Some("1.16.0".into())
            }
        );
        assert_eq!(
            installed_status("eini_beam", false, &l),
            InstalledStatus::Transitive {
                version: "2.2.5".into()
            }
        );
        assert_eq!(
            installed_status("jason", false, &l),
            InstalledStatus::NotInstalled
        );
        assert_eq!(
            installed_status("jason", true, &l),
            InstalledStatus::Direct { locked: None }
        );
    }
}
