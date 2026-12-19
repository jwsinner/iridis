//! Which generators a project has (ADR 0511), read from `deps/` without running anything,
//! so the form can list them in an untrusted project too (running needs trust).
//!
//! - Phoenix's `phx.gen.*` from `deps/phoenix/lib/mix/tasks`, with the version from
//!   `deps/phoenix/mix.exs` and the options from the tasks' `@switches`.
//! - `ecto.gen.migration` when `deps/ecto_sql` has it.
//! - Igniter's own tasks (`deps/igniter/lib/mix/tasks/igniter.*.ex`) and every package's
//!   `*.install` task whose source uses `Igniter.Mix.Task` (installers that only download
//!   a binary, such as `tailwind.install`, are not generators and are left out).

use std::path::Path;

use super::spec::{Generator, Supported};

/// A package's Igniter installer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installer {
    /// The task (`oban.install`).
    pub task: String,
    /// The `deps/` folder it was found in.
    pub package: String,
}

/// What the project has.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Available {
    /// Phoenix's version (`deps/phoenix/mix.exs`), if Phoenix is fetched.
    pub phoenix: Option<String>,
    /// The built-in generators present, in [`Generator::BUILT_IN`] order.
    pub built_in: Vec<Generator>,
    /// Other `phx.gen.*` tasks (`phx.gen.channel`, `phx.gen.notifier`, …).
    pub other_phx: Vec<String>,
    /// Igniter's own tasks (`igniter.install`, `igniter.gen.task`, …).
    pub igniter: Vec<String>,
    /// Packages' Igniter installers.
    pub installers: Vec<Installer>,
    /// Phoenix's generator options.
    pub supported: Supported,
}

impl Available {
    /// Whether the project has nothing to generate with (no Phoenix, Ecto SQL or Igniter
    /// in `deps/`, or `deps/` not fetched).
    pub fn is_empty(&self) -> bool {
        self.built_in.is_empty()
            && self.other_phx.is_empty()
            && self.igniter.is_empty()
            && self.installers.is_empty()
    }

    /// Installer task names (for [`Generator::is_igniter`]).
    pub fn installer_tasks(&self) -> Vec<String> {
        self.installers.iter().map(|i| i.task.clone()).collect()
    }
}

/// Phoenix generators that are not listed as their own form, in `other_phx`.
const PHX_SKIP: &[&str] = &["phx.gen", "phx.gen.cert", "phx.gen.secret"];

/// Task names under a `lib/mix/tasks` folder: `a.b.ex` → `a.b` (one level of
/// subfolders too, as some packages nest them).
fn tasks_in(dir: &Path) -> Vec<(String, std::path::PathBuf)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if let Ok(sub) = std::fs::read_dir(&p) {
                for s in sub.flatten() {
                    let sp = s.path();
                    if let Some(t) = task_name(&sp) {
                        out.push((t, sp));
                    }
                }
            }
        } else if let Some(t) = task_name(&p) {
            out.push((t, p));
        }
    }
    out.sort();
    out
}

fn task_name(p: &Path) -> Option<String> {
    let name = p.file_name()?.to_str()?;
    name.strip_suffix(".ex").map(str::to_owned)
}

/// `@version "1.8.19"` from a package's `mix.exs`.
fn package_version(mix_exs: &Path) -> Option<String> {
    let text = std::fs::read_to_string(mix_exs).ok()?;
    let at = text.find("@version")?;
    let rest = &text[at + "@version".len()..];
    let open = rest.find('"')?;
    let close = rest[open + 1..].find('"')?;
    Some(rest[open + 1..open + 1 + close].to_owned())
}

/// Reads `root/deps` (the Mix root: umbrella apps share it). A directory listing per
/// package and a read of each `*.install.ex`: a few milliseconds on a large project.
pub fn discover(root: &Path) -> Available {
    let deps = root.join("deps");
    let mut a = Available::default();
    let phx = deps.join("phoenix");
    if phx.is_dir() {
        a.phoenix = package_version(&phx.join("mix.exs"));
        let tasks = tasks_in(&phx.join("lib/mix/tasks"));
        let names: Vec<&str> = tasks.iter().map(|(t, _)| t.as_str()).collect();
        for g in Generator::BUILT_IN {
            if names.contains(&g.task()) {
                a.built_in.push(g);
            }
        }
        for t in names {
            if t.starts_with("phx.gen.")
                && !PHX_SKIP.contains(&t)
                && !Generator::BUILT_IN.iter().any(|g| g.task() == t)
            {
                a.other_phx.push(t.to_owned());
            }
        }
        a.supported = Supported::scan(root);
    }
    if deps
        .join("ecto_sql/lib/mix/tasks/ecto.gen.migration.ex")
        .is_file()
    {
        a.built_in.push(Generator::Migration);
    }
    if deps.join("igniter").is_dir() {
        for (t, _) in tasks_in(&deps.join("igniter/lib/mix/tasks")) {
            if t.starts_with("igniter.") {
                a.igniter.push(t);
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(&deps) {
        let mut pkgs: Vec<_> = rd.flatten().collect();
        pkgs.sort_by_key(|e| e.file_name());
        for e in pkgs {
            let pkg = e.file_name().to_string_lossy().into_owned();
            if pkg.starts_with('.') {
                continue;
            }
            for (t, path) in tasks_in(&e.path().join("lib/mix/tasks")) {
                if !t.ends_with(".install") {
                    continue;
                }
                let igniter =
                    std::fs::read_to_string(&path).is_ok_and(|s| s.contains("Igniter.Mix.Task"));
                if igniter {
                    a.installers.push(Installer {
                        task: t,
                        package: pkg.clone(),
                    });
                }
            }
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_phoenix_ecto_and_igniter_tasks() {
        let d = crate::testutil::TempDir::new("gen-catalog");
        let r = d.path();
        let w = |p: &str, s: &str| {
            let p = r.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        w(
            "deps/phoenix/mix.exs",
            "defmodule P do\n  @version \"1.8.19\"\nend\n",
        );
        for t in [
            "phx.gen.live",
            "phx.gen.auth",
            "phx.gen.channel",
            "phx.gen.secret",
        ] {
            w(&format!("deps/phoenix/lib/mix/tasks/{t}.ex"), "");
        }
        w(
            "deps/phoenix/lib/mix/tasks/phx.gen.context.ex",
            "@switches [binary_id: :boolean, merge_with_existing_context: :boolean]",
        );
        w("deps/ecto_sql/lib/mix/tasks/ecto.gen.migration.ex", "");
        w("deps/igniter/lib/mix/tasks/igniter.install.ex", "");
        w("deps/igniter/lib/mix/tasks/igniter.gen.task.ex", "");
        w(
            "deps/oban/lib/mix/tasks/oban.install.ex",
            "defmodule Mix.Tasks.Oban.Install do\n  use Igniter.Mix.Task\nend\n",
        );
        w(
            "deps/tailwind/lib/mix/tasks/tailwind.install.ex",
            "defmodule Mix.Tasks.Tailwind.Install do\n  use Mix.Task\nend\n",
        );
        let a = discover(r);
        assert_eq!(a.phoenix.as_deref(), Some("1.8.19"));
        assert_eq!(
            a.built_in,
            [
                Generator::Live,
                Generator::Context,
                Generator::Auth,
                Generator::Migration
            ]
        );
        assert_eq!(a.other_phx, ["phx.gen.channel"]);
        assert_eq!(a.igniter, ["igniter.gen.task", "igniter.install"]);
        assert_eq!(a.installer_tasks(), ["oban.install"]);
        assert!(
            a.supported
                .has(&Generator::Live, "merge_with_existing_context")
        );
        assert!(!a.supported.has(&Generator::Live, "no_scope"));
        assert!(discover(&r.join("nowhere")).is_empty());
    }
}
