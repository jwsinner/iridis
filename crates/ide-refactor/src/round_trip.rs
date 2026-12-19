//! Whole-tree tests: a plan applied through the C-17 change set, undone byte for byte
//! (moves included), and renamed back to the identity.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use proptest::prelude::*;

use crate::testutil::Tree;
use crate::{FunctionRename, ModuleRename, Plan, Project, Request, plan};

/// Every reference form the renames know, over a few files.
const CORPUS: &[(&str, &str)] = &[
    (
        "lib/shop/catalog.ex",
        "defmodule Shop.Catalog do\n  @moduledoc \"The catalog. See `Shop.Catalog.list/1`.\"\n\n  alias Shop.Catalog.Item\n\n  @doc \"Lists. See `list/1`.\"\n  @spec list(keyword()) :: [Item.t()]\n  def list(opts \\\\ [])\n  def list([]), do: []\n  def list(opts), do: opts |> Enum.map(& &1) |> list()\n\n  def every, do: &list/1\n  defdelegate find(id), to: Shop.Repo\n\n  defmodule Item do\n    @type t :: %__MODULE__{id: integer()}\n    defstruct [:id]\n  end\nend\n",
    ),
    (
        "lib/shop.ex",
        "defmodule Shop do\n  import Shop.Catalog, only: [list: 0]\n  alias Shop.Catalog\n  alias Shop.Catalog.Item, as: Thing\n  alias Shop.Catalog.{Item}\n  alias Shop.Repo\n\n  defdelegate items(opts), to: Catalog, as: :list\n  defdelegate list(opts), to: Shop.Catalog\n\n  def a, do: {list(), Catalog.list([]), &Catalog.list/0, %Thing{id: 1}, %Item{}, Repo}\n\n  def b(xs) do\n    xs\n    |> Shop.Catalog.list()\n    |> Enum.count()\n  end\nend\n",
    ),
    (
        "lib/shop_web/catalog_live.ex",
        "defmodule ShopWeb.CatalogLive do\n  alias Shop.Catalog\n  def mount(_, _, s), do: {:ok, Map.put(s, :items, Catalog.list())}\n  def kind, do: Elixir.Shop.Catalog\n  def name, do: inspect(Shop.Catalog.Item)\nend\n",
    ),
    (
        "test/shop/catalog_test.exs",
        "defmodule Shop.CatalogTest do\n  use ExUnit.Case, async: true\n  alias Shop.Catalog\n  test \"lists\", do: assert(Catalog.list() == [])\nend\n",
    ),
    (
        "lib/shop/repo.ex",
        "defmodule Shop.Repo do\n  def find(id), do: id\nend\n",
    ),
    (
        "mix.exs",
        "defmodule Shop.MixProject do\n  use Mix.Project\nend\n",
    ),
];

/// Every file and folder under `root`, with the files' bytes.
fn snapshot(root: &Path) -> (BTreeMap<String, String>, BTreeSet<String>) {
    fn walk(
        root: &Path,
        dir: &Path,
        files: &mut BTreeMap<String, String>,
        dirs: &mut BTreeSet<String>,
    ) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if p.is_dir() {
                dirs.insert(rel);
                walk(root, &p, files, dirs);
            } else {
                // Text, so a failure reads; equal strings are equal bytes.
                files.insert(rel, String::from_utf8(std::fs::read(&p).unwrap()).unwrap());
            }
        }
    }
    let (mut files, mut dirs) = (BTreeMap::new(), BTreeSet::new());
    walk(root, root, &mut files, &mut dirs);
    (files, dirs)
}

fn apply(root: &Path, plan: &Plan) -> ide_mix::generators::changes::Applied {
    assert!(!plan.is_blocked(), "{:#?}", plan.conflicts);
    plan.change_set(root, &BTreeSet::new())
        .apply(&BTreeSet::new())
        .unwrap()
}

fn module(from: &str, to: &str) -> Request {
    Request::RenameModule(ModuleRename::new(from, to))
}

fn function(m: &str, f: &str, arity: usize, to: &str) -> Request {
    Request::RenameFunction(FunctionRename {
        module: m.into(),
        name: f.into(),
        arity,
        to: to.into(),
        text: true,
    })
}

fn project(t: &Tree) -> Project {
    t.project()
}

#[test]
fn a_module_rename_with_moves_undoes_byte_for_byte() {
    let t = Tree::new(CORPUS);
    let before = snapshot(t.path());
    let p = plan(
        &module("Shop.Catalog", "Store.Inventory"),
        &project(&t),
        None,
    );
    let moved: Vec<_> = p
        .files
        .iter()
        .filter_map(|f| Some((f.rel.as_str(), f.moved_to.as_deref()?)))
        .collect();
    assert_eq!(
        moved,
        [
            ("lib/shop/catalog.ex", "lib/store/inventory.ex"),
            (
                "test/shop/catalog_test.exs",
                "test/store/inventory_test.exs"
            ),
        ]
    );
    let done = apply(t.path(), &p);
    let after = snapshot(t.path());
    assert!(!after.0.contains_key("lib/shop/catalog.ex"));
    let moved = &after.0["lib/store/inventory.ex"];
    assert!(
        moved.starts_with("defmodule Store.Inventory do\n"),
        "{moved}"
    );
    assert!(!after.0["lib/shop.ex"].contains("Catalog"));
    // What apply wrote is what the preview showed.
    for f in &p.files {
        assert_eq!(
            after.0[f.final_rel()].as_bytes(),
            f.after_bytes(),
            "{}",
            f.rel
        );
    }
    done.undo(false).unwrap();
    assert_eq!(snapshot(t.path()), before);
}

#[test]
fn a_function_rename_undoes_byte_for_byte() {
    let t = Tree::new(CORPUS);
    let before = snapshot(t.path());
    let p = plan(
        &function("Shop.Catalog", "list", 0, "entries"),
        &project(&t),
        None,
    );
    assert!(
        p.files.len() >= 4,
        "{:#?}",
        p.files.iter().map(|f| &f.rel).collect::<Vec<_>>()
    );
    let done = apply(t.path(), &p);
    let shop = std::fs::read_to_string(t.path().join("lib/shop.ex")).unwrap();
    assert!(shop.contains("only: [entries: 0]"), "{shop}");
    assert!(
        shop.contains("defdelegate items(opts), to: Catalog, as: :entries"),
        "{shop}"
    );
    assert!(
        shop.contains("defdelegate list(opts), to: Shop.Catalog, as: :entries"),
        "{shop}"
    );
    done.undo(false).unwrap();
    assert_eq!(snapshot(t.path()), before);
}

#[test]
fn undo_refuses_a_file_changed_since() {
    let t = Tree::new(CORPUS);
    let p = plan(
        &function("Shop.Catalog", "list", 0, "entries"),
        &project(&t),
        None,
    );
    let done = apply(t.path(), &p);
    std::fs::write(t.path().join("lib/shop.ex"), "changed").unwrap();
    assert!(done.undo(false).is_err());
    assert_eq!(
        std::fs::read_to_string(t.path().join("lib/shop.ex")).unwrap(),
        "changed"
    );
}

/// Words in the corpus: a new name must not be one, or renaming back would take it too.
fn taken(name: &str) -> bool {
    CORPUS.iter().any(|(_, s)| {
        s.match_indices(name).any(|(i, _)| {
            let b = s.as_bytes();
            let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
            (i == 0 || !word(b[i - 1])) && b.get(i + name.len()).is_none_or(|c| !word(*c))
        })
    })
}

fn function_name() -> impl Strategy<Value = String> {
    "[a-z][a-z0-9_]{1,10}[?!]?".prop_filter("a fresh, non-reserved name", |n| {
        !taken(n.trim_end_matches(['?', '!']))
            && !crate::is_kernel(n, 0)
            && !crate::is_kernel(n, 1)
            && crate::syntax::is_identifier(n)
    })
}

/// Two or more segments: after a rename to `Aaa`, `alias Aaa` names itself, so renaming
/// back cannot tell which references were written through it (ADR 0545).
fn module_name() -> impl Strategy<Value = String> {
    "[A-Z][a-z]{2,7}(\\.[A-Z][a-z]{2,7}){1,2}".prop_filter("a fresh module name", |n| {
        n.split('.').all(|s| !taken(s)) && !n.starts_with("Shop")
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn renaming_a_function_back_is_the_identity(to in function_name()) {
        let t = Tree::new(CORPUS);
        let before = snapshot(t.path());
        let there = plan(&function("Shop.Catalog", "list", 0, &to), &project(&t), None);
        prop_assert!(!there.is_blocked(), "{:#?}", there.conflicts);
        apply(t.path(), &there);
        prop_assert_ne!(&snapshot(t.path()), &before);
        let back = plan(&function("Shop.Catalog", &to, 0, "list"), &project(&t), None);
        apply(t.path(), &back);
        prop_assert_eq!(snapshot(t.path()).0, before.0);
    }

    #[test]
    fn renaming_a_module_back_is_the_identity(to in module_name()) {
        let t = Tree::new(CORPUS);
        let before = snapshot(t.path());
        let there = plan(&module("Shop.Catalog", &to), &project(&t), None);
        prop_assert!(!there.is_blocked(), "{:#?}", there.conflicts);
        apply(t.path(), &there);
        let back = plan(&module(&to, "Shop.Catalog"), &project(&t), None);
        apply(t.path(), &back);
        // Folders the first move made stay behind (empty); the files are the same.
        prop_assert_eq!(snapshot(t.path()).0, before.0);
    }
}

/// A pipeline as `mix format` writes it in a `def` body: on one line when it fits.
fn pipeline(stages: &[&str]) -> String {
    let one = format!("    x |> {}", stages.join(" |> "));
    let body = if one.len() <= crate::LINE_LENGTH {
        one
    } else {
        format!("    x\n    |> {}", stages.join("\n    |> "))
    };
    format!("defmodule A do\n  def f(x) do\n{body}\n  end\nend\n")
}

fn convert(src: &str, req: Request) -> String {
    let t = Tree::new(&[("lib/a.ex", src)]);
    let p = plan(&req, &t.project(), None);
    assert!(!p.is_blocked(), "{:#?}\n{src}", p.conflicts);
    let f = p.file("lib/a.ex").expect("an edit");
    String::from_utf8(f.after_bytes()).unwrap()
}

const STAGES: &[&str] = &[
    "Enum.map(&(&1 * 2))",
    "Enum.sum()",
    "String.trim()",
    "f(1, :a)",
    "Map.put(:key, [1, 2, 3])",
    "Enum.reduce(%{}, fn {k, v}, acc -> Map.put(acc, k, v) end)",
    "List.wrap()",
    "Keyword.get(:opts, \"a long default value to push the line past the limit\")",
];

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn a_pipeline_to_calls_and_back_is_the_identity(picks in prop::collection::vec(0..STAGES.len(), 1..6)) {
        let stages: Vec<&str> = picks.iter().map(|&i| STAGES[i]).collect();
        let src = pipeline(&stages);
        let last = src.rfind("|>").unwrap();
        let calls = convert(&src, Request::PipeToCall(crate::PipeToCall { rel: "lib/a.ex".into(), offset: last }));
        prop_assert!(!calls.contains("|>"), "{}", calls);
        let at = calls.find("def f(x) do\n").unwrap() + "def f(x) do\n".len();
        let at = at + calls[at..].len() - calls[at..].trim_start().len();
        let back = convert(&calls, Request::CallToPipe(crate::CallToPipe { rel: "lib/a.ex".into(), offset: at }));
        prop_assert_eq!(back, src, "via\n{}", calls);
    }
}
