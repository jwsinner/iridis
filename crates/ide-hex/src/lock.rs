//! `mix.lock` read as text (never evaluated, so safe in untrusted projects) and the
//! installed status of a package across a project's `mix.exs` files (PK-01, PK-03).
//!
//! The lock is the Elixir map Mix writes with `inspect/2`
//! (`"jason": {:hex, :jason, "1.4.4", "…", [:mix], [deps…], "hexpm", "…"}`); a small
//! reader for literal terms parses it. An entry that does not parse is counted in
//! [`MixLock::skipped`], not guessed. The parser lives in the `ide-mixlock` crate
//! (ADR 0261) and is re-exported here unchanged.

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
