//! Deterministic on-disk fixtures for walk tests and benchmarks (nothing committed;
//! generated under the target directory).
//!
//! - [`phoenix`]: a Phoenix-shaped project (contexts, controllers, HEEx templates, LiveViews,
//!   tests, migrations, assets, the Phoenix `.gitignore`) with `deps/` (60 packages),
//!   `_build/`, `cover/`, `doc/` and `.git/` populated like a real checkout after `mix
//!   compile`. `resources = 660` gives ≈10,000 walked entries.
//! - [`umbrella`]: `apps` Phoenix-shaped apps under `apps/`, sharing root `deps/` and
//!   `_build/`: `apps = 10` gives ≈100,000 walked entries (the large fixture).

#![allow(dead_code)]
#![allow(clippy::disallowed_macros)] // HOT-OK: fixture generation only

use std::fs;
use std::path::{Path, PathBuf};

/// Phoenix's generated `.gitignore` (phx.new 1.7/1.8).
pub const PHOENIX_GITIGNORE: &str = "\
# The directory Mix will write compiled artifacts to.
/_build/

# If you run \"mix test --cover\", coverage assets end up here.
/cover/

# The directory Mix downloads your dependencies sources to.
/deps/

# Where 3rd-party dependencies like ExDoc output generated docs.
/doc/

# If the VM crashes, it generates a dump, let's ignore it too.
erl_crash.dump

# Also ignore archive artifacts (built via \"mix archive.build\").
*.ez

# Temporary files, for example, from tests.
/tmp/

# Ignore package tarball (built via \"mix hex.build\").
app-*.tar

# Ignore assets that are produced by build tools.
/priv/static/assets/

# Ignore digested assets cache.
/priv/static/cache_manifest.json

# In case you use Node.js/npm, you want to ignore these.
npm-debug.log
/assets/node_modules/
";

fn w(root: &Path, rel: &str, body: &str, count: &mut usize) {
    let p = root.join(rel);
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(p, body).unwrap();
    *count += 1;
}

/// The Phoenix-shaped body of one app (everything but deps/_build/.git) under `base`.
fn app_body(root: &Path, base: &str, app: &str, resources: usize, n: &mut usize) {
    let b = |rel: &str| {
        if base.is_empty() {
            rel.to_owned()
        } else {
            format!("{base}/{rel}")
        }
    };
    let body = "defmodule M do\n  @moduledoc false\n  def f(x), do: x\nend\n";
    w(root, &b("mix.exs"), body, n);
    w(root, &b(".formatter.exs"), "[]\n", n);
    w(root, &b("README.md"), "# App\n", n);
    w(root, &b(".gitignore"), PHOENIX_GITIGNORE, n);
    for c in ["config", "dev", "prod", "runtime", "test"] {
        w(root, &b(&format!("config/{c}.exs")), "import Config\n", n);
    }
    for f in ["application", "repo", "mailer"] {
        w(root, &b(&format!("lib/{app}/{f}.ex")), body, n);
    }
    w(root, &b(&format!("lib/{app}.ex")), body, n);
    for f in ["endpoint", "router", "telemetry", "gettext"] {
        w(root, &b(&format!("lib/{app}_web/{f}.ex")), body, n);
    }
    w(
        root,
        &b(&format!("lib/{app}_web/components/core_components.ex")),
        body,
        n,
    );
    w(
        root,
        &b(&format!("lib/{app}_web/components/layouts.ex")),
        body,
        n,
    );
    w(
        root,
        &b(&format!("lib/{app}_web/components/layouts/root.html.heex")),
        "<html></html>\n",
        n,
    );
    for r in 0..resources {
        let ctx = format!("ctx_{:02}", r % 40);
        let res = format!("res_{r:04}");
        w(root, &b(&format!("lib/{app}/{ctx}/{res}.ex")), body, n);
        if r % 40 == r / 40 % 40 {
            w(root, &b(&format!("lib/{app}/{ctx}.ex")), body, n);
        }
        w(
            root,
            &b(&format!("lib/{app}_web/controllers/{res}_controller.ex")),
            body,
            n,
        );
        w(
            root,
            &b(&format!("lib/{app}_web/controllers/{res}_html.ex")),
            body,
            n,
        );
        for t in ["index", "show", "edit", "new"] {
            w(
                root,
                &b(&format!(
                    "lib/{app}_web/controllers/{res}_html/{t}.html.heex"
                )),
                "<div></div>\n",
                n,
            );
        }
        for f in ["index", "show", "form_component"] {
            w(
                root,
                &b(&format!("lib/{app}_web/live/{res}_live/{f}.ex")),
                body,
                n,
            );
        }
        w(
            root,
            &b(&format!("test/{app}/{ctx}/{res}_test.exs")),
            body,
            n,
        );
        w(
            root,
            &b(&format!(
                "test/{app}_web/controllers/{res}_controller_test.exs"
            )),
            body,
            n,
        );
        w(
            root,
            &b(&format!(
                "priv/repo/migrations/2024{r:010}_create_{res}.exs"
            )),
            body,
            n,
        );
    }
    for f in ["conn_case", "data_case"] {
        w(root, &b(&format!("test/support/{f}.ex")), body, n);
    }
    w(root, &b("test/test_helper.exs"), "ExUnit.start()\n", n);
    for f in [
        "js/app.js",
        "css/app.css",
        "vendor/topbar.js",
        "tailwind.config.js",
    ] {
        w(root, &b(&format!("assets/{f}")), "//\n", n);
    }
    for f in [
        "favicon.ico",
        "robots.txt",
        "images/logo.svg",
        "assets/app.js",
        "assets/app.css",
    ] {
        w(root, &b(&format!("priv/static/{f}")), "x\n", n);
    }
    w(root, &b("priv/gettext/en/LC_MESSAGES/errors.po"), "\n", n);
    w(root, &b("priv/gettext/errors.pot"), "\n", n);
    for i in 0..20 {
        w(root, &b(&format!("cover/Elixir.M{i}.html")), "x\n", n);
        w(root, &b(&format!("doc/M{i}.html")), "x\n", n);
    }
    w(root, &b("erl_crash.dump"), "x\n", n);
}

fn deps_and_build(root: &Path, n: &mut usize) {
    let body = "defmodule Dep do\nend\n";
    for p in 0..60 {
        let pkg = format!("pkg_{p:02}");
        w(root, &format!("deps/{pkg}/mix.exs"), body, n);
        w(root, &format!("deps/{pkg}/hex_metadata.config"), "{}\n", n);
        w(root, &format!("deps/{pkg}/.hex"), "x", n);
        for f in 0..30 {
            w(
                root,
                &format!("deps/{pkg}/lib/{pkg}/mod_{f:02}.ex"),
                body,
                n,
            );
            w(
                root,
                &format!("_build/dev/lib/{pkg}/ebin/Elixir.Pkg{p}.Mod{f}.beam"),
                "x",
                n,
            );
        }
        w(
            root,
            &format!("_build/dev/lib/{pkg}/ebin/{pkg}.app"),
            "x",
            n,
        );
    }
    for o in 0..256 {
        w(
            root,
            &format!(".git/objects/{o:02x}/0000000000000000000000000000000000000"),
            "x",
            n,
        );
    }
    w(root, ".git/HEAD", "ref: refs/heads/main\n", n);
}

/// Creates the Phoenix fixture under `dir` (once: a marker file records completion).
/// Returns the root.
pub fn phoenix(dir: &Path, resources: usize) -> PathBuf {
    let root = dir.join(format!("phoenix-{resources}"));
    if root.join(".fixture-done").exists() {
        return root;
    }
    let _ = fs::remove_dir_all(&root);
    let mut n = 0;
    app_body(&root, "", "app", resources, &mut n);
    deps_and_build(&root, &mut n);
    fs::write(root.join(".fixture-done"), n.to_string()).unwrap();
    root
}

/// Creates the umbrella fixture under `dir` (once). Returns the root.
pub fn umbrella(dir: &Path, apps: usize, resources: usize) -> PathBuf {
    let root = dir.join(format!("umbrella-{apps}x{resources}"));
    if root.join(".fixture-done").exists() {
        return root;
    }
    let _ = fs::remove_dir_all(&root);
    let mut n = 0;
    w(
        &root,
        "mix.exs",
        "defmodule Umbrella.MixProject do\nend\n",
        &mut n,
    );
    w(&root, ".gitignore", PHOENIX_GITIGNORE, &mut n);
    for a in 0..apps {
        let app = format!("app_{a:02}");
        app_body(&root, &format!("apps/{app}"), &app, resources, &mut n);
    }
    deps_and_build(&root, &mut n);
    fs::write(root.join(".fixture-done"), n.to_string()).unwrap();
    root
}

/// Where fixtures go: `target/tmp` (a real disk file system, not tmpfs).
pub fn fixture_dir() -> PathBuf {
    let base = option_env!("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp"));
    let d = base.join("ide-fs-fixtures");
    fs::create_dir_all(&d).unwrap();
    d
}
