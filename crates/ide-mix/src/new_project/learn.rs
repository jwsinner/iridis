//! "Learn Elixir in Iridis" (N-01; ADRs 0690, 0691): a guided project whose exercises are
//! failing ExUnit tests. The wizard offers it next to `mix new` and `mix phx.new`.
//!
//! - **Written, not generated:** the files are embedded in the binary
//!   (`templates/learn/`) and written by [`write`] through the same staging folder the
//!   generators use, so creating it runs no process, needs no network and is the same on
//!   every machine. The app and module names replace `learn_elixir` and `LearnElixir`.
//! - **Offline unless asked:** exercises 1–8 need nothing but Elixir. Exercise 9 (a
//!   Phoenix route) is written only with [`Options::phoenix`], which adds
//!   `{:phoenix, "~> 1.8"}` to `mix.exs`; the wizard fetches it after opening, as for
//!   any project with dependencies.
//! - **The catalog is here:** [`EXERCISES`] names each exercise's test file, the file the
//!   answer goes in, and its guide and reference pages. The test cockpit counts progress
//!   from it ([`progress`]); a test checks the templates say the same.
//! - **Reference solutions** (`templates/learn-solutions/`) are not embedded: only the
//!   gated tests (`tests/learn.rs`) read them, to check that solved exercises pass and
//!   unsolved ones fail with their message.

use std::path::{Path, PathBuf};

use super::stage::{StageError, Staging};

/// A documentation link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    /// What the link says (`Pattern matching`).
    pub label: &'static str,
    /// The page.
    pub url: &'static str,
}

/// One exercise of the learning project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exercise {
    /// 1-based, the order to do them in.
    pub number: u8,
    /// Short title (`Pattern matching`).
    pub title: &'static str,
    /// The test file, relative to the project, `/` separators.
    pub test_file: &'static str,
    /// Where the answer goes, relative to the project, with the template's app name
    /// (`learn_elixir`); see [`Exercise::code_file`].
    code_file: &'static str,
    /// The Elixir (or Phoenix) guide page that explains the idea.
    pub guide: Link,
    /// The API reference page for it.
    pub reference: Link,
    /// Needs Phoenix (written only with [`Options::phoenix`]).
    pub phoenix: bool,
}

impl Exercise {
    /// Where the answer goes in a project whose app is `app`.
    pub fn code_file(&self, app: &str) -> String {
        rename(self.code_file, app, "")
    }
}

const fn link(label: &'static str, url: &'static str) -> Link {
    Link { label, url }
}

/// Every exercise, in order.
pub const EXERCISES: &[Exercise] = &[
    Exercise {
        number: 1,
        title: "Pattern matching",
        test_file: "test/exercises/01_patterns_test.exs",
        code_file: "lib/learn_elixir/patterns.ex",
        guide: link(
            "Pattern matching",
            "https://hexdocs.pm/elixir/pattern-matching.html",
        ),
        reference: link(
            "Patterns and guards",
            "https://hexdocs.pm/elixir/patterns-and-guards.html",
        ),
        phoenix: false,
    },
    Exercise {
        number: 2,
        title: "Function clauses and guards",
        test_file: "test/exercises/02_clauses_test.exs",
        code_file: "lib/learn_elixir/clauses.ex",
        guide: link(
            "Modules and functions",
            "https://hexdocs.pm/elixir/modules-and-functions.html",
        ),
        reference: link(
            "Guards",
            "https://hexdocs.pm/elixir/patterns-and-guards.html#guards",
        ),
        phoenix: false,
    },
    Exercise {
        number: 3,
        title: "Pipes and Enum",
        test_file: "test/exercises/03_pipes_test.exs",
        code_file: "lib/learn_elixir/pipes.ex",
        guide: link(
            "The pipe operator",
            "https://hexdocs.pm/elixir/enumerable-and-streams.html#the-pipe-operator",
        ),
        reference: link("Enum", "https://hexdocs.pm/elixir/Enum.html"),
        phoenix: false,
    },
    Exercise {
        number: 4,
        title: "Maps",
        test_file: "test/exercises/04_inventory_test.exs",
        code_file: "lib/learn_elixir/inventory.ex",
        guide: link(
            "Keyword lists and maps",
            "https://hexdocs.pm/elixir/keywords-and-maps.html",
        ),
        reference: link("Map", "https://hexdocs.pm/elixir/Map.html"),
        phoenix: false,
    },
    Exercise {
        number: 5,
        title: "Structs",
        test_file: "test/exercises/05_account_test.exs",
        code_file: "lib/learn_elixir/account.ex",
        guide: link("Structs", "https://hexdocs.pm/elixir/structs.html"),
        reference: link(
            "defstruct/1",
            "https://hexdocs.pm/elixir/Kernel.html#defstruct/1",
        ),
        phoenix: false,
    },
    Exercise {
        number: 6,
        title: "Tagged tuples and with",
        test_file: "test/exercises/06_signup_test.exs",
        code_file: "lib/learn_elixir/signup.ex",
        guide: link(
            "Using with",
            "https://hexdocs.pm/elixir/docs-tests-and-with.html#using-with",
        ),
        reference: link(
            "with/1",
            "https://hexdocs.pm/elixir/Kernel.SpecialForms.html#with/1",
        ),
        phoenix: false,
    },
    Exercise {
        number: 7,
        title: "Processes and GenServer",
        test_file: "test/exercises/07_counter_test.exs",
        code_file: "lib/learn_elixir/counter.ex",
        guide: link(
            "Client-server with GenServer",
            "https://hexdocs.pm/elixir/genservers.html",
        ),
        reference: link("GenServer", "https://hexdocs.pm/elixir/GenServer.html"),
        phoenix: false,
    },
    Exercise {
        number: 8,
        title: "Supervisors",
        test_file: "test/exercises/08_bakery_test.exs",
        code_file: "lib/learn_elixir/bakery.ex",
        guide: link(
            "Supervision trees and applications",
            "https://hexdocs.pm/elixir/supervisor-and-application.html",
        ),
        reference: link("Supervisor", "https://hexdocs.pm/elixir/Supervisor.html"),
        phoenix: false,
    },
    Exercise {
        number: 9,
        title: "A Phoenix route",
        test_file: "test/exercises/09_phoenix_route_test.exs",
        code_file: "lib/learn_elixir_web/router.ex",
        guide: link("Routing", "https://hexdocs.pm/phoenix/routing.html"),
        reference: link(
            "Phoenix.Router",
            "https://hexdocs.pm/phoenix/Phoenix.Router.html",
        ),
        phoenix: true,
    },
];

/// The app name the templates are written with.
pub const TEMPLATE_APP: &str = "learn_elixir";
/// The module name the templates are written with.
pub const TEMPLATE_MODULE: &str = "LearnElixir";

/// The project's files: path (with the template's names) and text.
const FILES: &[(&str, &str, Only)] = &[
    (
        ".formatter.exs",
        include_str!("../../templates/learn/.formatter.exs"),
        Only::Always,
    ),
    (
        ".gitignore",
        include_str!("../../templates/learn/.gitignore"),
        Only::Always,
    ),
    (
        "README.md",
        include_str!("../../templates/learn/README.md"),
        Only::Always,
    ),
    (
        "mix.exs",
        include_str!("../../templates/learn/mix.exs"),
        Only::Always,
    ),
    (
        "config/config.exs",
        include_str!("../../templates/learn/config/config.exs"),
        Only::Phoenix,
    ),
    (
        "lib/learn_elixir.ex",
        include_str!("../../templates/learn/lib/learn_elixir.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/patterns.ex",
        include_str!("../../templates/learn/lib/learn_elixir/patterns.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/clauses.ex",
        include_str!("../../templates/learn/lib/learn_elixir/clauses.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/pipes.ex",
        include_str!("../../templates/learn/lib/learn_elixir/pipes.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/inventory.ex",
        include_str!("../../templates/learn/lib/learn_elixir/inventory.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/account.ex",
        include_str!("../../templates/learn/lib/learn_elixir/account.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/signup.ex",
        include_str!("../../templates/learn/lib/learn_elixir/signup.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/counter.ex",
        include_str!("../../templates/learn/lib/learn_elixir/counter.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/application.ex",
        include_str!("../../templates/learn/lib/learn_elixir/application.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir/bakery.ex",
        include_str!("../../templates/learn/lib/learn_elixir/bakery.ex"),
        Only::Always,
    ),
    (
        "lib/learn_elixir_web/router.ex",
        include_str!("../../templates/learn/lib/learn_elixir_web/router.ex"),
        Only::Phoenix,
    ),
    (
        "lib/learn_elixir_web/controllers/hello_controller.ex",
        include_str!("../../templates/learn/lib/learn_elixir_web/controllers/hello_controller.ex"),
        Only::Phoenix,
    ),
    (
        "test/test_helper.exs",
        include_str!("../../templates/learn/test/test_helper.exs"),
        Only::Always,
    ),
    (
        "test/exercises/01_patterns_test.exs",
        include_str!("../../templates/learn/test/exercises/01_patterns_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/02_clauses_test.exs",
        include_str!("../../templates/learn/test/exercises/02_clauses_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/03_pipes_test.exs",
        include_str!("../../templates/learn/test/exercises/03_pipes_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/04_inventory_test.exs",
        include_str!("../../templates/learn/test/exercises/04_inventory_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/05_account_test.exs",
        include_str!("../../templates/learn/test/exercises/05_account_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/06_signup_test.exs",
        include_str!("../../templates/learn/test/exercises/06_signup_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/07_counter_test.exs",
        include_str!("../../templates/learn/test/exercises/07_counter_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/08_bakery_test.exs",
        include_str!("../../templates/learn/test/exercises/08_bakery_test.exs"),
        Only::Always,
    ),
    (
        "test/exercises/09_phoenix_route_test.exs",
        include_str!("../../templates/learn/test/exercises/09_phoenix_route_test.exs"),
        Only::Phoenix,
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Only {
    Always,
    Phoenix,
}

/// What the wizard asks about the learning project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Include exercise 9 and Phoenix (from hex.pm) as a dependency.
    pub phoenix: bool,
}

/// The exercises a project created with `opts` has.
pub fn exercises(opts: Options) -> impl Iterator<Item = &'static Exercise> {
    EXERCISES.iter().filter(move |e| opts.phoenix || !e.phoenix)
}

/// `text` with the template's names replaced: `LearnElixir` by `module` (when not
/// empty) and `learn_elixir` by `app`.
fn rename(text: &str, app: &str, module: &str) -> String {
    let t = if module.is_empty() {
        text.to_owned()
    } else {
        text.replace(TEMPLATE_MODULE, module)
    };
    t.replace(TEMPLATE_APP, app)
}

/// Keeps or drops the lines marked for one variant. A line whose text starts with
/// `# iridis:phoenix ` or `<!-- iridis:phoenix --> ` is kept without the marker when
/// `phoenix`, else dropped; `iridis:no-phoenix` the other way round.
fn variant(text: &str, phoenix: bool) -> String {
    const MARKS: [(&str, bool); 4] = [
        ("# iridis:phoenix ", true),
        ("<!-- iridis:phoenix --> ", true),
        ("# iridis:no-phoenix ", false),
        ("<!-- iridis:no-phoenix --> ", false),
    ];
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let body = line.trim_start();
        let indent = &line[..line.len() - body.len()];
        match MARKS.iter().find(|(m, _)| body.starts_with(m)) {
            Some((m, when)) if *when == phoenix => {
                out.push_str(indent);
                out.push_str(&body[m.len()..]);
            }
            Some(_) => {}
            None => out.push_str(line),
        }
    }
    out
}

/// The project's files for `app` and `module`: relative path (`/` separators) and text,
/// sorted by path.
pub fn files(app: &str, module: &str, opts: Options) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = FILES
        .iter()
        .filter(|(_, _, only)| opts.phoenix || *only == Only::Always)
        .map(|(path, text, _)| {
            (
                rename(path, app, ""),
                rename(&variant(text, opts.phoenix), app, module),
            )
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// The file tree the wizard previews (the paths of [`files`]).
pub fn tree(app: &str, opts: Options) -> Vec<String> {
    let mut v: Vec<String> = FILES
        .iter()
        .filter(|(_, _, only)| opts.phoenix || *only == Only::Always)
        .map(|(path, _, _)| rename(path, app, ""))
        .collect();
    v.sort();
    v
}

/// The file to open after creating the project: the first exercise.
pub fn first_file(app: &str) -> String {
    EXERCISES[0].code_file(app)
}

/// Writes the project into `location/folder` through a staging folder (nothing is left
/// behind on error). Returns the new project's root.
pub fn write(
    location: &Path,
    folder: &str,
    app: &str,
    module: &str,
    opts: Options,
) -> Result<PathBuf, StageError> {
    let staging = Staging::create(location, folder)?;
    let root = staging.project_dir();
    for (rel, text) in files(app, module, opts) {
        let p = root.join(&rel);
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(StageError::Io)?;
        }
        std::fs::write(&p, text).map_err(StageError::Io)?;
    }
    staging.commit()
}

/// Whether `root` is a learning project: it has the first exercise's test file. Reads
/// one file's metadata.
pub fn detect(root: &Path) -> bool {
    root.join(EXERCISES[0].test_file).is_file()
}

/// One exercise's state in the latest results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Every test in its file passed.
    Solved,
    /// Some test failed.
    Unsolved,
    /// Its tests have not run yet (or not all of them).
    NotRun,
}

/// Progress through the exercises a project has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Each exercise present in the project, with its state.
    pub exercises: Vec<(&'static Exercise, State)>,
}

impl Progress {
    /// Solved exercises.
    pub fn solved(&self) -> usize {
        self.exercises
            .iter()
            .filter(|(_, s)| *s == State::Solved)
            .count()
    }

    /// Exercises in the project.
    pub fn total(&self) -> usize {
        self.exercises.len()
    }

    /// The first exercise not solved yet.
    pub fn next(&self) -> Option<&'static Exercise> {
        self.exercises
            .iter()
            .find(|(_, s)| *s != State::Solved)
            .map(|(e, _)| *e)
    }

    /// "3 of 9 solved".
    pub fn summary(&self) -> String {
        if self.total() > 0 && self.solved() == self.total() {
            return format!("All {} solved", self.total());
        }
        format!("{} of {} solved", self.solved(), self.total())
    }
}

/// Progress from test results: `present` says whether a test file (relative path) is in
/// the project; `results` yields each known test's file (relative, `/` separators) and
/// whether it passed (`None`: not run). An exercise is solved when it has results and all
/// of them passed.
pub fn progress<'a>(
    present: impl Fn(&str) -> bool,
    results: impl IntoIterator<Item = (&'a str, Option<bool>)>,
) -> Progress {
    #[derive(Clone, Copy, Default)]
    struct Tally {
        passed: usize,
        failed: usize,
        not_run: usize,
    }
    let mut tally = [Tally::default(); EXERCISES.len()];
    for (file, passed) in results {
        if let Some(i) = EXERCISES.iter().position(|e| e.test_file == file) {
            let t = &mut tally[i];
            match passed {
                Some(true) => t.passed += 1,
                Some(false) => t.failed += 1,
                None => t.not_run += 1,
            }
        }
    }
    let exercises = EXERCISES
        .iter()
        .zip(tally)
        .filter(|(e, _)| present(e.test_file))
        .map(|(e, t)| {
            let s = if t.failed > 0 {
                State::Unsolved
            } else if t.passed > 0 && t.not_run == 0 {
                State::Solved
            } else {
                State::NotRun
            };
            (e, s)
        })
        .collect();
    Progress { exercises }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_and_the_files_agree() {
        assert_eq!(EXERCISES.len(), 9);
        let all = files("learn_elixir", "LearnElixir", Options { phoenix: true });
        let text = |p: &str| {
            &all.iter()
                .find(|(q, _)| q == p)
                .unwrap_or_else(|| panic!("{p} is not written"))
                .1
        };
        let readme = text("README.md");
        let helper = text("lib/learn_elixir.ex");
        for (i, e) in EXERCISES.iter().enumerate() {
            assert_eq!(usize::from(e.number), i + 1);
            let code = text(&e.code_file("learn_elixir"));
            let test = text(e.test_file);
            // The guide page is named where the learner looks: the module docs, the test
            // file and the README.
            let page = e.guide.url.split('#').next().unwrap();
            assert!(code.contains(page), "{}: {page}", e.code_file);
            assert!(test.contains(page), "{}: {page}", e.test_file);
            assert!(readme.contains(page), "README: {page}");
            assert!(
                helper.contains(page.rsplit('/').next().unwrap()),
                "helper: {page}"
            );
            assert!(
                code.contains(e.reference.url),
                "{}: {}",
                e.code_file,
                e.reference.url
            );
            assert!(
                readme.contains(&e.code_file("learn_elixir")),
                "README: {}",
                e.code_file
            );
        }
    }

    #[test]
    fn names_are_replaced_everywhere() {
        let v = files("ledger", "Ledger", Options { phoenix: true });
        for (path, text) in &v {
            assert!(!path.contains("learn_elixir"), "{path}");
            assert!(!text.contains("learn_elixir"), "{path}");
            assert!(!text.contains("LearnElixir"), "{path}");
        }
        let mix = &v.iter().find(|(p, _)| p == "mix.exs").unwrap().1;
        assert!(mix.contains("defmodule Ledger.MixProject"));
        assert!(mix.contains("app: :ledger"));
        assert!(v.iter().any(|(p, _)| p == "lib/ledger_web/router.ex"));
        let router = &v
            .iter()
            .find(|(p, _)| p == "lib/ledger_web/router.ex")
            .unwrap()
            .1;
        assert!(router.contains("defmodule LedgerWeb.Router"));
    }

    #[test]
    fn phoenix_is_opt_in() {
        let off = files("learn_elixir", "LearnElixir", Options::default());
        assert!(
            off.iter()
                .all(|(p, _)| !p.contains("_web/") && !p.contains("09_"))
        );
        let mix = &off.iter().find(|(p, _)| p == "mix.exs").unwrap().1;
        assert!(
            !mix.contains("phoenix") && !mix.contains("iridis:"),
            "{mix}"
        );
        assert!(
            mix.contains("    [\n      # Packages from hex.pm go here"),
            "{mix}"
        );
        let readme = &off.iter().find(|(p, _)| p == "README.md").unwrap().1;
        assert!(!readme.contains("iridis:") && !readme.contains("| 9 |"));
        assert!(readme.contains("There is one more exercise, a Phoenix route."));
        assert_eq!(exercises(Options::default()).count(), 8);

        let on = files("learn_elixir", "LearnElixir", Options { phoenix: true });
        let mix = &on.iter().find(|(p, _)| p == "mix.exs").unwrap().1;
        assert!(mix.contains("\n      {:phoenix, \"~> 1.8\"}\n"), "{mix}");
        let readme = &on.iter().find(|(p, _)| p == "README.md").unwrap().1;
        assert!(readme.contains("\n| 9 | A Phoenix route |") && !readme.contains("one more"));
        assert_eq!(
            tree("learn_elixir", Options { phoenix: true }),
            on.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn writes_through_staging_and_detects() {
        let loc = std::env::temp_dir().join(format!("iridis-learn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&loc);
        std::fs::create_dir_all(&loc).unwrap();
        let root = write(
            &loc,
            "learn_elixir",
            "learn_elixir",
            "LearnElixir",
            Options::default(),
        )
        .unwrap();
        assert!(detect(&root));
        assert!(root.join(first_file("learn_elixir")).is_file());
        let left: Vec<_> = std::fs::read_dir(&loc)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("learn_elixir")]);
        assert!(
            write(
                &loc,
                "learn_elixir",
                "learn_elixir",
                "LearnElixir",
                Options::default()
            )
            .is_err(),
            "an existing project is never overwritten"
        );
        std::fs::remove_dir_all(&loc).unwrap();
    }

    #[test]
    fn progress_counts_exercises_whose_tests_all_passed() {
        let present = |f: &str| !f.contains("09_");
        let r = [
            ("test/exercises/01_patterns_test.exs", Some(true)),
            ("test/exercises/01_patterns_test.exs", Some(true)),
            ("test/exercises/02_clauses_test.exs", Some(true)),
            ("test/exercises/02_clauses_test.exs", Some(false)),
            ("test/exercises/03_pipes_test.exs", Some(true)),
            ("test/exercises/03_pipes_test.exs", None),
            ("test/exercises/04_inventory_test.exs", Some(true)),
            ("test/other_test.exs", Some(false)),
        ];
        let p = progress(present, r);
        assert_eq!(p.total(), 8);
        assert_eq!(p.solved(), 2);
        assert_eq!(p.summary(), "2 of 8 solved");
        assert_eq!(p.next().map(|e| e.number), Some(2));
        assert_eq!(p.exercises[2].1, State::NotRun, "one test still to run");
        let all = progress(
            |_| true,
            EXERCISES.iter().map(|e| (e.test_file, Some(true))),
        );
        assert_eq!(all.summary(), "All 9 solved");
        assert_eq!(all.next(), None);
    }
}
