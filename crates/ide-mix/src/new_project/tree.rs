//! The file tree a generator will write, predicted from its template lists (ADR 0484):
//! Mix 1.20's `mix new` (`Mix.Tasks.New`) and `phx_new` 1.8's `Phx.New.Single`,
//! `Phx.New.Umbrella`, `Phx.New.Web`, `Phx.New.Ecto` and `Phx.New.Mailer`. The gated
//! tests compare it with what the generators really write. Igniter installers add files
//! the wizard cannot know in advance; the preview says so and lists the base tree.
//!
//! Paths are relative to the project folder, `/`-separated and sorted; an empty directory
//! ends in `/`.

use super::names;
use super::spec::{Kind, PhoenixOptions, Spec};

/// The predicted tree of `spec` (installer additions not included).
pub fn expected(spec: &Spec) -> Vec<String> {
    let mut v = match spec.kind {
        Kind::Mix if spec.mix.umbrella => mix_umbrella(),
        Kind::Mix => mix_single(&names::underscore(&spec.module_name()), spec.mix.sup),
        Kind::Phoenix if spec.phoenix.umbrella => phx_umbrella(&spec.app, &spec.phoenix),
        Kind::Phoenix => phx_single(&spec.app, &spec.phoenix),
    };
    v.sort();
    v.dedup();
    v
}

fn mix_single(file: &str, sup: bool) -> Vec<String> {
    let mut v: Vec<String> = [".formatter.exs", ".gitignore", "README.md", "mix.exs"]
        .map(String::from)
        .into();
    v.push(format!("lib/{file}.ex"));
    if sup {
        v.push(format!("lib/{file}/application.ex"));
    }
    v.push("test/test_helper.exs".into());
    v.push(format!("test/{file}_test.exs"));
    v
}

fn mix_umbrella() -> Vec<String> {
    [
        ".formatter.exs",
        ".gitignore",
        "README.md",
        "mix.exs",
        "apps/",
        "config/config.exs",
    ]
    .map(String::from)
    .into()
}

/// `Phx.New.Single.gen_assets/1`, with paths under `web`.
fn assets(v: &mut Vec<String>, web: &str, o: &PhoenixOptions) {
    let mut add = |p: &str| v.push(format!("{web}{p}"));
    add("priv/static/robots.txt");
    add("priv/static/favicon.ico");
    if o.html || o.esbuild {
        if o.esbuild {
            add("assets/js/app.js");
            add("assets/vendor/topbar.js");
            add("assets/tsconfig.json");
        } else {
            add("priv/static/assets/js/app.js");
        }
    }
    if o.html || o.tailwind {
        if o.tailwind {
            add("assets/css/app.css");
            add("assets/vendor/heroicons.js");
        } else {
            add("priv/static/assets/css/app.css");
            add("priv/static/assets/default.css");
        }
    }
}

fn ecto(v: &mut Vec<String>, root: &str, app: &str) {
    for p in [
        format!("lib/{app}/repo.ex"),
        "priv/repo/migrations/.formatter.exs".into(),
        "priv/repo/seeds.exs".into(),
        "test/support/data_case.ex".into(),
    ] {
        v.push(format!("{root}{p}"));
    }
}

/// `html` and `gettext` templates of the web side; `web` is the folder prefix, `lw` the
/// web lib name.
fn web_html_gettext(v: &mut Vec<String>, web: &str, lw: &str, o: &PhoenixOptions) {
    if o.html {
        for p in [
            format!("lib/{lw}/controllers/error_html.ex"),
            format!("test/{lw}/controllers/error_html_test.exs"),
            format!("lib/{lw}/components/core_components.ex"),
            format!("lib/{lw}/controllers/page_controller.ex"),
            format!("lib/{lw}/controllers/page_html.ex"),
            format!("lib/{lw}/controllers/page_html/home.html.heex"),
            format!("test/{lw}/controllers/page_controller_test.exs"),
            format!("lib/{lw}/components/layouts/root.html.heex"),
            format!("lib/{lw}/components/layouts.ex"),
            "priv/static/images/logo.svg".into(),
        ] {
            v.push(format!("{web}{p}"));
        }
    }
    if o.gettext {
        for p in [
            format!("lib/{lw}/gettext.ex"),
            "priv/gettext/en/LC_MESSAGES/errors.po".into(),
            "priv/gettext/errors.pot".into(),
        ] {
            v.push(format!("{web}{p}"));
        }
    }
}

fn phx_single(app: &str, o: &PhoenixOptions) -> Vec<String> {
    let lw = format!("{app}_web");
    let mut v: Vec<String> = [
        "config/config.exs",
        "config/dev.exs",
        "config/prod.exs",
        "config/runtime.exs",
        "config/test.exs",
        "mix.exs",
        "README.md",
        ".formatter.exs",
        ".gitignore",
        "test/support/conn_case.ex",
        "test/test_helper.exs",
    ]
    .map(String::from)
    .into();
    v.push(format!("lib/{app}/application.ex"));
    v.push(format!("lib/{app}.ex"));
    v.push(format!("lib/{lw}/controllers/error_json.ex"));
    v.push(format!("lib/{lw}/endpoint.ex"));
    v.push(format!("lib/{lw}/router.ex"));
    v.push(format!("lib/{lw}/telemetry.ex"));
    v.push(format!("lib/{lw}.ex"));
    v.push(format!("test/{lw}/controllers/error_json_test.exs"));
    if o.agents_md {
        v.push("AGENTS.md".into());
    }
    if o.database.flag_value().is_some() {
        ecto(&mut v, "", app);
    }
    web_html_gettext(&mut v, "", &lw, o);
    if o.mailer {
        v.push(format!("lib/{app}/mailer.ex"));
    }
    assets(&mut v, "", o);
    v
}

fn phx_umbrella(app: &str, o: &PhoenixOptions) -> Vec<String> {
    let lw = format!("{app}_web");
    let (a, w) = (format!("apps/{app}/"), format!("apps/{lw}/"));
    let mut v: Vec<String> = [
        ".gitignore",
        "config/config.exs",
        "config/dev.exs",
        "config/test.exs",
        "config/prod.exs",
        "config/runtime.exs",
        "mix.exs",
        "README.md",
        ".formatter.exs",
    ]
    .map(String::from)
    .into();
    if o.agents_md {
        v.push("AGENTS.md".into());
    }
    // Phx.New.Web
    for p in [
        format!("lib/{lw}.ex"),
        format!("lib/{lw}/application.ex"),
        format!("lib/{lw}/endpoint.ex"),
        format!("lib/{lw}/router.ex"),
        format!("lib/{lw}/telemetry.ex"),
        format!("lib/{lw}/controllers/error_json.ex"),
        "mix.exs".into(),
        "README.md".into(),
        ".gitignore".into(),
        "test/test_helper.exs".into(),
        "test/support/conn_case.ex".into(),
        format!("test/{lw}/controllers/error_json_test.exs"),
        ".formatter.exs".into(),
    ] {
        v.push(format!("{w}{p}"));
    }
    v.push(format!("{w}test/{lw}/channels/"));
    web_html_gettext(&mut v, &w, &lw, o);
    if o.html {
        v.push(format!("{w}assets/vendor/topbar.js"));
    }
    assets(&mut v, &w, o);
    // Phx.New.Ecto
    for p in [
        format!("lib/{app}/application.ex"),
        format!("lib/{app}.ex"),
        "test/test_helper.exs".into(),
        "README.md".into(),
        "mix.exs".into(),
        ".gitignore".into(),
        ".formatter.exs".into(),
    ] {
        v.push(format!("{a}{p}"));
    }
    if o.database.flag_value().is_some() {
        ecto(&mut v, &a, app);
    }
    if o.mailer {
        v.push(format!("{a}lib/{app}/mailer.ex"));
    }
    v
}

/// The tree as indented display lines (`lib/`, `  demo.ex`), directories first.
pub fn display_lines(paths: &[String]) -> Vec<(usize, String, bool)> {
    use std::collections::BTreeMap;
    #[derive(Default)]
    struct Node {
        dirs: BTreeMap<String, Node>,
        files: Vec<String>,
    }
    let mut root = Node::default();
    for p in paths {
        let (dir_only, p) = match p.strip_suffix('/') {
            Some(d) => (true, d),
            None => (false, p.as_str()),
        };
        let parts: Vec<&str> = p.split('/').collect();
        let mut n = &mut root;
        let last = parts.len() - 1;
        for (i, part) in parts.iter().enumerate() {
            if i == last && !dir_only {
                n.files.push((*part).to_owned());
            } else {
                n = n.dirs.entry((*part).to_owned()).or_default();
            }
        }
    }
    fn walk(n: &Node, depth: usize, out: &mut Vec<(usize, String, bool)>) {
        for (name, d) in &n.dirs {
            out.push((depth, format!("{name}/"), true));
            walk(d, depth + 1, out);
        }
        let mut files = n.files.clone();
        files.sort_by_key(|f| f.to_lowercase());
        for f in files {
            out.push((depth, f, false));
        }
    }
    let mut out = Vec::new();
    walk(&root, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::new_project::spec::Database;

    #[test]
    fn mix_new_tree() {
        let mut s = Spec::new(Kind::Mix, "demo", "/w");
        assert_eq!(
            expected(&s),
            [
                ".formatter.exs",
                ".gitignore",
                "README.md",
                "lib/demo.ex",
                "mix.exs",
                "test/demo_test.exs",
                "test/test_helper.exs"
            ]
        );
        s.mix.sup = true;
        s.module = Some("Acme.Demo".into());
        let t = expected(&s);
        assert!(t.contains(&"lib/acme/demo/application.ex".to_string()));
        assert!(t.contains(&"test/acme/demo_test.exs".to_string()));
    }

    #[test]
    fn phoenix_default_tree_has_the_45_files_phx_new_writes() {
        let s = Spec::new(Kind::Phoenix, "demo", "/w");
        let t = expected(&s);
        assert_eq!(t.len(), 45);
        assert!(t.contains(&"lib/demo/repo.ex".to_string()));
        assert!(t.contains(&"assets/vendor/heroicons.js".to_string()));
        let mut s2 = s.clone();
        s2.phoenix.database = Database::None;
        s2.phoenix.tailwind = false;
        let t2 = expected(&s2);
        assert!(!t2.contains(&"lib/demo/repo.ex".to_string()));
        assert!(t2.contains(&"priv/static/assets/default.css".to_string()));
    }

    #[test]
    fn display_lines_nest_directories_first() {
        let l = display_lines(&["mix.exs".into(), "lib/a.ex".into(), "apps/".into()]);
        assert_eq!(
            l,
            [
                (0, "apps/".to_string(), true),
                (0, "lib/".to_string(), true),
                (1, "a.ex".to_string(), false),
                (0, "mix.exs".to_string(), false)
            ]
        );
    }
}
