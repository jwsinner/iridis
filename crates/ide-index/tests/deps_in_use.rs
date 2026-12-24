//! IEX-04 (ADR 1155): a dependency removed from `mix.exs` leaves the index, though Mix keeps
//! it in `deps/` and in `mix.lock`; transitive dependencies stay, from the lock's entries
//! and a Git dependency's own `mix.exs`.

// HOT-OK: test code formats sources and messages; not a hot path.
#![allow(clippy::disallowed_macros)]

use std::fs;
use std::path::{Path, PathBuf};

use ide_index::{IndexOptions, deps_in_use, index_workspace};

fn scratch(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ide-index-deps-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

const SUM: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn hex(app: &str, deps: &[&str]) -> String {
    let deps: Vec<String> = deps
        .iter()
        .map(|d| format!("{{:{d}, \"~> 1.0\", [hex: :{d}, repo: \"hexpm\", optional: false]}}"))
        .collect();
    format!(
        "  \"{app}\": {{:hex, :{app}, \"1.0.0\", \"{SUM}\", [:mix], [{}], \"hexpm\", \"{SUM}\"}},\n",
        deps.join(", ")
    )
}

fn module_file(dir: &Path, module: &str) {
    fs::create_dir_all(dir.join("lib")).unwrap();
    fs::write(
        dir.join("lib/m.ex"),
        format!("defmodule {module} do\n  def f, do: :ok\nend\n"),
    )
    .unwrap();
}

/// A project using `a` (which uses `b`) and the Git dependency `g` (whose mix.exs uses
/// `h`), with `c` removed from mix.exs but still in the lock and in `deps/`.
fn project(tag: &str, deps_fn: &str) -> PathBuf {
    let root = scratch(tag);
    fs::write(
        root.join("mix.exs"),
        format!(
            "defmodule App.MixProject do\n  use Mix.Project\n  def project, do: [app: :app, deps: deps()]\n{deps_fn}\nend\n"
        ),
    )
    .unwrap();
    let mut lock = String::from("%{\n");
    lock.push_str(&hex("a", &["b"]));
    lock.push_str(&hex("b", &[]));
    lock.push_str(&hex("c", &[]));
    lock.push_str(&hex("h", &[]));
    lock.push_str(
        "  \"g\": {:git, \"https://example.invalid/g.git\", \"0123456789abcdef\", []},\n",
    );
    lock.push_str("}\n");
    fs::write(root.join("mix.lock"), lock).unwrap();
    for (d, m) in [("a", "A"), ("b", "B"), ("c", "C"), ("g", "G"), ("h", "H")] {
        module_file(&root.join("deps").join(d), m);
    }
    fs::write(
        root.join("deps/g/mix.exs"),
        "defmodule G.MixProject do\n  use Mix.Project\n  def project, do: [app: :g]\n  defp deps, do: [{:h, \"~> 1.0\"}]\nend\n",
    )
    .unwrap();
    module_file(&root, "App");
    root
}

fn modules(root: &Path) -> Vec<String> {
    let idx = index_workspace(root, &IndexOptions::default()).unwrap();
    let mut v: Vec<String> = idx
        .table
        .candidates()
        .iter()
        .map(|c| idx.table.name(c.module).to_owned())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Main indexed every folder in `deps/`: `C` was still offered after its removal.
#[test]
fn a_removed_dependency_leaves_the_index_and_transitive_ones_stay() {
    let root = project(
        "removed",
        "  defp deps do\n    [\n      {:a, \"~> 1.0\"},\n      {:g, git: \"https://example.invalid/g.git\"}\n    ]\n  end",
    );
    let used = deps_in_use(&root).expect("known from the files");
    assert_eq!(
        used.iter().map(String::as_str).collect::<Vec<_>>(),
        ["a", "b", "g", "h"]
    );
    let m = modules(&root);
    for want in ["A", "App", "B", "G", "H"] {
        assert!(m.iter().any(|x| x == want), "{want} missing: {m:?}");
    }
    assert!(
        !m.iter().any(|x| x == "C"),
        "the removed dependency is indexed: {m:?}"
    );
    let _ = fs::remove_dir_all(&root);
}

/// A `deps/0` built by code can't be read from the file: everything stays indexed.
#[test]
fn deps_built_by_code_keep_every_dependency() {
    let root = project(
        "code",
        "  defp deps, do: base() ++ [{:a, \"~> 1.0\"}]\n  defp base, do: []",
    );
    assert_eq!(deps_in_use(&root), None);
    assert!(modules(&root).iter().any(|x| x == "C"));
    let _ = fs::remove_dir_all(&root);
}
