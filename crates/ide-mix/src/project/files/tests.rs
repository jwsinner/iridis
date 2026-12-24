use super::*;
use crate::testutil::TempDir;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(name)
}

fn copy_dir(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for e in std::fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let (p, q) = (e.path(), dst.join(e.file_name()));
        if e.file_type().unwrap().is_dir() {
            copy_dir(&p, &q);
        } else {
            std::fs::copy(&p, &q).unwrap();
        }
    }
}

fn names(m: &ProjectModel) -> Vec<&str> {
    m.apps.iter().map(|a| a.name.as_str()).collect()
}

#[test]
fn library_fixture() {
    let t = TempDir::new("files-lib");
    let root = t.path().join("library");
    copy_dir(&fixture("library"), &root);
    let m = detect(&root);
    assert_eq!(m.origin, Origin::Provisional);
    assert!(!m.umbrella);
    assert_eq!(m.root, root);
    assert_eq!(names(&m), ["sample_bank"]);
    let a = &m.apps[0];
    assert!(a.name_declared);
    assert_eq!(a.dir, root);
    assert_eq!(a.version.as_deref(), Some("0.1.0"), "through @version");
    assert_eq!(a.source_paths, ["lib"]);
    assert_eq!(a.test_paths, ["test"]);
    assert!(a.paths_exact && a.deps_exact);
    let got: Vec<String> = a
        .deps
        .iter()
        .map(|d| {
            format!(
                "{} {:?} only={:?} runtime={:?}",
                d.name, d.requirement, d.options.only, d.options.runtime
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            r#"ex_doc Some("~> 0.34") only=["dev"] runtime=Some(false)"#,
            r#"dialyxir Some("~> 1.4") only=["dev"] runtime=Some(false)"#,
            r#"credo Some("~> 1.7") only=["dev"] runtime=Some(false)"#,
        ]
    );
    assert_eq!(
        a.source_dirs().collect::<Vec<_>>(),
        [root.join("lib")],
        "absolute source dirs for the index"
    );
}

#[test]
fn umbrella_fixture() {
    let t = TempDir::new("files-umb");
    let root = t.path().join("umbrella");
    copy_dir(&fixture("umbrella"), &root);
    let m = detect(&root);
    assert_eq!(m.origin, Origin::Provisional);
    assert!(m.umbrella);
    assert_eq!(m.apps_path.as_deref(), Some("apps"));
    assert_eq!(names(&m), ["ledger", "notify"]);
    let ledger = &m.apps[0];
    assert_eq!(ledger.dir, root.join("apps/ledger"));
    assert_eq!(ledger.source_paths, ["lib"]);
    assert!(ledger.paths_exact);
    assert!(ledger.deps.is_empty() && ledger.deps_exact);
    let notify = &m.apps[1];
    // elixirc_paths(Mix.env()): union of the helper's clauses, flagged inexact.
    assert_eq!(notify.source_paths, ["lib", "test/support"]);
    assert!(!notify.paths_exact);
    assert_eq!(notify.deps.len(), 1);
    assert_eq!(notify.deps[0].name, "ledger");
    assert!(notify.deps[0].options.in_umbrella);
    assert_eq!(notify.deps[0].requirement, None);
    assert_eq!(
        m.app_for(&root.join("apps/notify/lib/notify.ex"))
            .map(|a| a.name.as_str()),
        Some("notify")
    );
}

#[test]
fn no_mix_project_lists_candidates() {
    let t = TempDir::new("files-none");
    t.write("backend/mix.exs", "defmodule B.MixProject do end");
    t.write("docs/readme.md", "x");
    let m = detect(t.path());
    assert_eq!(
        m.origin,
        Origin::FileMode(FileModeReason::NoMixProject {
            candidates: vec![t.path().join("backend")]
        })
    );
    assert!(m.apps.is_empty());
}

#[test]
fn inline_deps_options_and_paths() {
    let t = TempDir::new("files-inline");
    t.write(
        "mix.exs",
        r#"
defmodule X.MixProject do
  use Mix.Project
  @app :x_app
  def project, do: [
    app: @app,
    version: "1.2.#{3}",
    elixirc_paths: ["lib", "gen"],
    test_paths: ["spec"],
    deps: [
      {:local, path: "../local", only: [:dev, :test]},
      {:gh, github: "o/r", tag: "v1"},
      {:opt, "~> 1.0", optional: true, override: true},
      some_helper_dep(),
      # a comment
      {:g, git: "https://x/g.git", runtime: false, manager: :rebar3}
    ]
  ]
end
"#,
    );
    let m = detect(t.path());
    let a = &m.apps[0];
    assert_eq!(a.name, "x_app");
    assert_eq!(a.version, None, "interpolated string is not a literal");
    assert_eq!(a.source_paths, ["lib", "gen"]);
    assert_eq!(a.test_paths, ["spec"]);
    assert!(a.paths_exact);
    assert!(!a.deps_exact, "the helper call element is not readable");
    let d: Vec<&str> = a.deps.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(d, ["local", "gh", "opt", "g"]);
    let o = &a.deps[0].options;
    assert_eq!(
        (o.path.as_deref(), &o.only[..]),
        (Some("../local"), &["dev".to_owned(), "test".to_owned()][..])
    );
    let o = &a.deps[1].options;
    assert_eq!(o.github.as_deref(), Some("o/r"));
    assert_eq!(o.other, [("tag".to_owned(), "\"v1\"".to_owned())]);
    let o = &a.deps[2].options;
    assert!(o.optional && o.override_);
    assert_eq!(a.deps[2].requirement.as_deref(), Some("~> 1.0"));
    let o = &a.deps[3].options;
    assert_eq!(o.git.as_deref(), Some("https://x/g.git"));
    assert_eq!(o.runtime, Some(false));
    assert_eq!(o.other, [("manager".to_owned(), ":rebar3".to_owned())]);
}

#[test]
fn dynamic_values_are_flagged_not_guessed() {
    let t = TempDir::new("files-dyn");
    t.mkdir("weird_dir");
    let root = t.path().join("weird_dir");
    std::fs::write(
        root.join("mix.exs"),
        r#"
defmodule W.MixProject do
  use Mix.Project
  def project do
    [app: String.to_atom("w"), elixirc_paths: paths(), deps: deps()]
  end
  defp paths, do: Enum.map(["lib"], & &1)
  defp deps do
    if System.get_env("CI"), do: [], else: [{:a, "1.0.0"}]
  end
end
"#,
    )
    .unwrap();
    let a = &detect(&root).apps[0];
    assert_eq!(a.name, "weird_dir");
    assert!(!a.name_declared);
    assert_eq!(a.source_paths, ["lib"]);
    assert!(!a.paths_exact);
    assert!(a.deps.is_empty() && !a.deps_exact);
}

#[test]
fn umbrella_detection_rules() {
    // No apps_path, no app:, apps/*/mix.exs → conventional umbrella.
    let t = TempDir::new("files-umb-conv");
    t.write(
        "mix.exs",
        "defmodule U.MixProject do\n def project, do: [deps: []]\nend\n",
    );
    t.write(
        "apps/b/mix.exs",
        "defmodule B.MixProject do\n def project, do: [app: :b]\nend\n",
    );
    t.write(
        "apps/a/mix.exs",
        "defmodule A.MixProject do\n def project, do: [app: :a]\nend\n",
    );
    t.write("apps/not_an_app/README.md", "x");
    let m = detect(t.path());
    assert!(m.umbrella);
    assert_eq!(names(&m), ["a", "b"]);

    // A single app with an apps/ folder is not an umbrella.
    let t2 = TempDir::new("files-umb-not");
    t2.write(
        "mix.exs",
        "defmodule S.MixProject do\n def project, do: [app: :s]\nend\n",
    );
    t2.write("apps/x/mix.exs", "defmodule X.MixProject do\nend\n");
    let m = detect(t2.path());
    assert!(!m.umbrella);
    assert_eq!(names(&m), ["s"]);

    // Custom apps_path and an `apps:` filter.
    let t3 = TempDir::new("files-umb-custom");
    t3.write(
        "mix.exs",
        "defmodule U.MixProject do\n def project, do: [apps_path: \"services\", apps: [:one]]\nend\n",
    );
    t3.write(
        "services/one/mix.exs",
        "defmodule O.MixProject do\n def project, do: [app: :one]\nend\n",
    );
    t3.write(
        "services/two/mix.exs",
        "defmodule T.MixProject do\n def project, do: [app: :two]\nend\n",
    );
    let m = detect(t3.path());
    assert_eq!(m.apps_path.as_deref(), Some("services"));
    assert_eq!(names(&m), ["one"]);

    // A child without a readable app: falls back to its folder name, flagged.
    let t4 = TempDir::new("files-umb-noname");
    t4.write(
        "mix.exs",
        "defmodule U.MixProject do\n def project, do: [apps_path: \"apps\"]\nend\n",
    );
    t4.write("apps/kid/mix.exs", "this is not elixir (((");
    let m = detect(t4.path());
    assert_eq!(names(&m), ["kid"]);
    assert!(!m.apps[0].name_declared);
}

#[test]
fn parse_is_fast_enough_for_the_open_path() {
    let t = TempDir::new("files-time");
    let root = t.path().join("umbrella");
    copy_dir(&fixture("umbrella"), &root);
    let t0 = std::time::Instant::now();
    for _ in 0..20 {
        let _ = detect(&root);
    }
    let per = t0.elapsed() / 20;
    eprintln!("provisional detect (umbrella fixture): {per:?}");
    // Generous bound for debug builds; the release figure is in docs/perf/c-02-probe.md.
    assert!(per < std::time::Duration::from_millis(100), "{per:?}");
}

/// ELS-01: the Mix projects of a monorepo are found a few levels down; dependencies, build
/// output, hidden folders and an umbrella's own apps are not candidates.
#[test]
fn mix_roots_below_a_monorepo() {
    let t = TempDir::new("files-roots");
    let p = "defmodule P.MixProject do end";
    t.write("services/api/mix.exs", p);
    t.write("services/api/deps/plug/mix.exs", p);
    t.write("services/api/_build/dev/lib/x/mix.exs", p);
    t.write("elixir/umbrella/mix.exs", p);
    t.write("elixir/umbrella/apps/web/mix.exs", p);
    t.write("tools/a/b/c/mix.exs", p); // four levels: too deep
    t.write("deps/x/mix.exs", p);
    t.write("node_modules/phoenix/mix.exs", p);
    t.write(".git/x/mix.exs", p);
    t.write("frontend/package.json", "{}");
    assert_eq!(
        mix_roots_below(t.path()),
        [
            t.path().join("elixir/umbrella"),
            t.path().join("services/api")
        ]
    );
    let m = detect(t.path());
    assert_eq!(
        m.origin,
        Origin::FileMode(FileModeReason::NoMixProject {
            candidates: vec![
                t.path().join("elixir/umbrella"),
                t.path().join("services/api")
            ]
        })
    );
}
