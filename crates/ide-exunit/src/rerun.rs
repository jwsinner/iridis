//! Exact rerun commands (spec TE-04, W2; ADR 0094).
//!
//! - **Rerun test (same seed)** — [`TestRun::rerun_test`]: from the suite's app directory,
//!   `mix test <file>:<line> --seed N` plus the original run's configuration flags. When
//!   another test of the run shares that file and line (tests generated in a
//!   comprehension), `<file> --only "test:<name>" --seed N` instead. Reproduces the test's
//!   seeded randomness, not the original ordering.
//! - **Rerun original selection (same seed)** — [`TestRun::rerun_selection`]: the original
//!   arguments with `--seed N`. Reproduces the ordering. `--failed` and `--stale` select
//!   from state that the run itself changed, so they are replaced by the explicit tests or
//!   files the run selected.
//! - **Rerun all failed** — [`TestRun::rerun_failed`]: explicit locations of the run's
//!   failed and invalid tests, with the run's seed and configuration; not `--failed`, whose
//!   manifest any later `mix test` in a terminal overwrites.
//!
//! Filters: when locations are given, Mix replaces every include and exclude filter with
//! the locations (`Keyword.merge` of the path options in `Mix.Tasks.Test`), and an
//! `--include` next to `--only` widens the selection (filters are ORed). Single-test and
//! failed-test reruns therefore drop the original `--include`, `--exclude` and `--only`:
//! the command shown is the command that takes effect.
//!
//! Async tests and anything scheduling-dependent can still behave differently
//! ([`RERUN_CAVEAT`]).

use std::path::PathBuf;

use crate::model::{RunRequest, Status, TestKey, TestRecord, TestRun, relative_slash};

/// What the UI says next to both rerun actions (TE-04).
pub const RERUN_CAVEAT: &str =
    "Async tests and other scheduling-dependent behavior can still differ between runs.";

/// Above this many explicit locations, "rerun all failed" uses `mix test --failed` (the
/// Windows command line is limited to 32,767 characters).
pub const MAX_EXPLICIT_LOCATIONS: usize = 400;

/// `mix test` switches that take a value (Mix 1.19/1.20 `@switches`, plus `-n`).
const VALUE_SWITCHES: &[&str] = &[
    "--export-coverage",
    "--max-cases",
    "--max-failures",
    "--max-requires",
    "--include",
    "--exclude",
    "--seed",
    "--name-pattern",
    "-n",
    "--only",
    "--timeout",
    "--formatter",
    "--slowest",
    "--slowest-modules",
    "--partitions",
    "--profile-require",
    "--exit-status",
    "--repeat-until-failure",
];

/// Switches that select tests (dropped when a rerun selects its own tests).
const SELECTION_SWITCHES: &[&str] = &[
    "--only",
    "--name-pattern",
    "-n",
    "--failed",
    "--stale",
    "--partitions",
    "--repeat-until-failure",
    "--seed",
];

/// Which rerun action a command implements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RerunKind {
    /// Rerun test (same seed).
    Test,
    /// Rerun original selection (same seed).
    Selection,
    /// Rerun all failed.
    Failed,
}

/// A rerun: what to pass to [`crate::ExUnitRunner::start`], and how to show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RerunCommand {
    /// Which action.
    pub kind: RerunKind,
    /// Directory and arguments after `mix test`.
    pub request: RunRequest,
    /// The seed it reproduces.
    pub seed: u64,
    /// Set when the command is less exact than the action promises, with the reason (e.g.
    /// `--failed` used because there were too many failures to list).
    pub note: Option<String>,
    /// For [`RerunKind::Test`]: the test it reruns, so the command can be rebuilt against
    /// the sources as they are now ([`crate::Catalog::relocate`]; JB-29, ADR 1141).
    pub test: Option<TestKey>,
    /// How many leading [`RunRequest::args`] select the tests; the rest are the original
    /// configuration flags and the seed.
    pub selection: usize,
}

impl RerunCommand {
    /// The command line: `mix test <args>` (always run with `MIX_ENV=test`).
    pub fn argv(&self) -> Vec<String> {
        let mut v = Vec::with_capacity(self.request.args.len() + 2);
        v.push("mix".to_owned());
        v.push("test".to_owned());
        v.extend(self.request.args.iter().cloned());
        v
    }

    /// The command as a user would type it in a terminal opened in [`RunRequest::cwd`],
    /// quoted for the platform's usual shell (POSIX `sh`; on Windows, PowerShell and cmd
    /// both accept the double-quoted form). For "Copy reproduction" (W2).
    pub fn display(&self) -> String {
        display_mix_test(&self.request.args)
    }
}

/// `mix test <args>` quoted for the platform's usual shell (see [`RerunCommand::display`]).
pub(crate) fn display_mix_test(args: &[String]) -> String {
    let mut s = String::from("mix test");
    for a in args {
        s.push(' ');
        push_quoted(&mut s, a);
    }
    s
}

pub(crate) fn push_quoted(out: &mut String, arg: &str) {
    let plain = !arg.is_empty()
        && arg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b));
    if plain {
        out.push_str(arg);
    } else if cfg!(windows) {
        out.push('"');
        for c in arg.chars() {
            if c == '"' {
                out.push('`');
            }
            out.push(c);
        }
        out.push('"');
    } else {
        out.push('\'');
        for c in arg.chars() {
            if c == '\'' {
                out.push_str("'\\''");
            } else {
                out.push(c);
            }
        }
        out.push('\'');
    }
}

/// One parsed `mix test` argument.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Arg {
    /// A path or `path:line` location.
    Positional(String),
    /// A switch with its raw tokens (`["--seed", "5"]` or `["--seed=5"]`).
    Switch { name: String, tokens: Vec<String> },
}

fn parse(args: &[String]) -> Vec<Arg> {
    let mut out = Vec::with_capacity(args.len());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a.starts_with('-') && a.len() > 1 {
            let (name, inline) = match a.split_once('=') {
                Some((n, _)) => (n.to_owned(), true),
                None => (a.clone(), false),
            };
            let mut tokens = vec![a.clone()];
            if !inline
                && VALUE_SWITCHES.contains(&name.as_str())
                && let Some(v) = it.next()
            {
                tokens.push(v.clone());
            }
            out.push(Arg::Switch { name, tokens });
        } else {
            out.push(Arg::Positional(a.clone()));
        }
    }
    out
}

/// The original configuration flags (everything that is not a selection or a filter),
/// as tokens.
fn configuration(args: &[String]) -> Vec<String> {
    parse(args)
        .into_iter()
        .filter_map(|a| match a {
            Arg::Switch { name, tokens }
                if !SELECTION_SWITCHES.contains(&name.as_str())
                    && !matches!(name.as_str(), "--include" | "--exclude") =>
            {
                Some(tokens)
            }
            _ => None,
        })
        .flatten()
        .collect()
}

fn has_switch(args: &[String], switch: &str) -> bool {
    parse(args)
        .iter()
        .any(|a| matches!(a, Arg::Switch { name, .. } if name == switch))
}

impl TestRun {
    /// How to select exactly `t` (paths relative to `base`), with a note when the
    /// selection is wider.
    fn select_one(
        &self,
        t: &TestRecord,
        base: Option<&std::path::Path>,
    ) -> Option<(Select, Option<String>)> {
        let file = t.key.file.as_deref()?;
        let rel = relative_slash(file, base);
        let in_file = |o: &&TestRecord| o.suite == t.suite && o.key.file == t.key.file;
        let shared = t.key.line.is_none()
            || self
                .tests()
                .iter()
                .filter(in_file)
                .any(|o| o.key.line == t.key.line && o.key.name != t.key.name);
        let location = t.key.line.map(|l| format!("{rel}:{l}"));
        // Several modules in the file (ELS-08, ADR 1141): Mix takes a line as "the closest
        // test at or before it" in each module, so a location is exact only when no other
        // module has a test at or before it; a name is exact when no other module has it.
        let other = |o: &&TestRecord| o.key.module != t.key.module;
        let modules = self.tests().iter().filter(in_file).any(|o| other(&o));
        let same_name = modules
            && self
                .tests()
                .iter()
                .filter(in_file)
                .filter(other)
                .any(|o| o.key.name == t.key.name);
        let before = modules
            && self
                .tests()
                .iter()
                .filter(in_file)
                .filter(other)
                .any(|o| matches!((o.key.line, t.key.line), (Some(ol), Some(tl)) if ol <= tl));
        let by_name = |location| Select::ByName {
            file: rel.clone(),
            only: format!("test:{}", t.key.name),
            location,
        };
        Some(match location {
            Some(location) if !shared && !before => (Select::Location(location), None),
            location if !same_name => (by_name(location), None),
            location => (
                by_name(location),
                Some(
                    "another module in this file has a test with the same name: both run"
                        .to_owned(),
                ),
            ),
        })
    }

    /// **Rerun test (same seed)** for the test with `key`: `None` if the run has no such
    /// test, no file for it, or no seed (its suite never started).
    pub fn rerun_test(&self, key: &TestKey) -> Option<RerunCommand> {
        let t = self.get(key)?;
        let suite = self.suites.get(t.suite)?;
        let (select, note) = self.select_one(t, Some(&suite.app_dir))?;
        let mut args = match select {
            Select::Location(l) => vec![l],
            Select::ByName { file, only, .. } => vec![file, "--only".to_owned(), only],
        };
        let selection = args.len();
        args.extend(configuration(&self.request.args));
        args.push("--seed".to_owned());
        args.push(suite.info.seed.to_string());
        Some(RerunCommand {
            kind: RerunKind::Test,
            request: RunRequest {
                cwd: suite.app_dir.clone(),
                args,
            },
            seed: suite.info.seed,
            note,
            test: Some(t.key.clone()),
            selection,
        })
    }

    /// **Rerun original selection (same seed)**: `None` if no suite started (no seed).
    /// Uses the first suite's seed (an umbrella run from the root shares one seed across
    /// apps: ExUnit persists the generated seed).
    pub fn rerun_selection(&self) -> Option<RerunCommand> {
        let seed = self.suites.first()?.info.seed;
        let orig = &self.request.args;
        let stateful = has_switch(orig, "--failed") || has_switch(orig, "--stale");
        let mut args: Vec<String> = Vec::with_capacity(orig.len() + 2);
        let mut note = None;
        if stateful {
            // The selection came from Mix's manifests, which this run rewrote: name what it
            // selected instead (tests that ran; for --stale, their files).
            let stale = has_switch(orig, "--stale");
            let mut seen: Vec<String> = Vec::new();
            for t in self.tests() {
                if matches!(t.status, Status::Excluded(_) | Status::NotRun) {
                    continue;
                }
                let Some(file) = t.key.file.as_deref() else {
                    continue;
                };
                let loc = if stale {
                    relative_slash(file, Some(&self.request.cwd))
                } else {
                    format!(
                        "{}:{}",
                        relative_slash(file, Some(&self.request.cwd)),
                        t.key.line.unwrap_or(0)
                    )
                };
                if !seen.contains(&loc) {
                    seen.push(loc);
                }
            }
            args.extend(seen);
            note = Some(format!(
                "{} replaced by the tests it selected in run {:016x}",
                if stale { "--stale" } else { "--failed" },
                self.run_id
            ));
            for a in parse(orig) {
                match a {
                    Arg::Switch { name, .. }
                        if matches!(name.as_str(), "--failed" | "--stale" | "--seed") => {}
                    Arg::Switch { tokens, .. } => args.extend(tokens),
                    Arg::Positional(p) => args.push(p),
                }
            }
        } else {
            for a in parse(orig) {
                match a {
                    Arg::Switch { name, .. } if name == "--seed" => {}
                    Arg::Switch { tokens, .. } => args.extend(tokens),
                    Arg::Positional(p) => args.push(p),
                }
            }
        }
        args.push("--seed".to_owned());
        args.push(seed.to_string());
        let selection = args.len() - 2;
        Some(RerunCommand {
            kind: RerunKind::Selection,
            request: RunRequest {
                cwd: self.request.cwd.clone(),
                args,
            },
            seed,
            note,
            test: None,
            selection,
        })
    }

    /// **Rerun all failed**: one command (from the app directory if all failures are in one
    /// app, else from the run's directory with `apps/<app>/…` paths, which Mix routes to
    /// each app). `None` if nothing failed.
    pub fn rerun_failed(&self) -> Option<RerunCommand> {
        let failed: Vec<&TestRecord> = self.failed().collect();
        let first = failed.first()?;
        let seed = self.seed(first.suite)?;
        let one_app = failed.iter().all(|t| {
            self.suites.get(t.suite).map(|s| &s.app_dir)
                == self.suites.get(first.suite).map(|s| &s.app_dir)
        });
        let cwd: PathBuf = if one_app {
            self.suites[first.suite].app_dir.clone()
        } else {
            self.request.cwd.clone()
        };
        let mut args: Vec<String> = Vec::new();
        let mut note = None;
        if failed.len() > MAX_EXPLICIT_LOCATIONS {
            args.push("--failed".to_owned());
            note = Some(format!(
                "{} failures: too many to list, so this uses `mix test --failed` (the \
                 failures of the most recent run in this project)",
                failed.len()
            ));
        } else {
            let mut select_note = None;
            let selects: Vec<Select> = failed
                .iter()
                .filter_map(|t| self.select_one(t, Some(&cwd)))
                .map(|(s, n)| {
                    select_note = select_note.take().or(n);
                    s
                })
                .collect();
            let any_location = selects.iter().any(|s| matches!(s, Select::Location(_)));
            let mut only: Vec<String> = Vec::new();
            let mut shared = 0usize;
            for sel in selects {
                match sel {
                    Select::Location(l) => push_unique(&mut args, l),
                    // Locations replace --only filters (module docs), so with any location
                    // in the command a shared line is selected by location: its siblings
                    // run too.
                    Select::ByName {
                        location: Some(l), ..
                    } if any_location => {
                        shared += 1;
                        push_unique(&mut args, l);
                    }
                    Select::ByName { file, only: o, .. } => {
                        push_unique(&mut args, file);
                        only.push(o);
                    }
                }
            }
            if shared > 0 {
                note = Some(format!(
                    "{shared} failed test(s) share a line with other tests (generated in a \
                     comprehension); those run too"
                ));
            }
            for o in only {
                args.push("--only".to_owned());
                args.push(o);
            }
            note = note.or(select_note);
        }
        let selection = args.len();
        args.extend(configuration(&self.request.args));
        args.push("--seed".to_owned());
        args.push(seed.to_string());
        Some(RerunCommand {
            kind: RerunKind::Failed,
            request: RunRequest { cwd, args },
            seed,
            note,
            test: None,
            selection,
        })
    }
}

/// How a rerun selects one test.
enum Select {
    /// `file:line`.
    Location(String),
    /// `file --only test:<name>`; `location` is the shared `file:line`, if known.
    ByName {
        file: String,
        only: String,
        location: Option<String>,
    },
}

fn push_unique(v: &mut Vec<String>, s: String) {
    if !v.contains(&s) {
        v.push(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_value_switches_and_positionals() {
        let a = parse(&s(&[
            "test/a_test.exs:3",
            "--seed",
            "5",
            "--trace",
            "--include=slow",
            "-n",
            "foo",
        ]));
        assert_eq!(a.len(), 5);
        assert_eq!(a[0], Arg::Positional("test/a_test.exs:3".into()));
        assert!(
            matches!(&a[1], Arg::Switch { name, tokens } if name == "--seed" && tokens.len() == 2)
        );
        assert!(
            matches!(&a[3], Arg::Switch { name, tokens } if name == "--include" && tokens.len() == 1)
        );
        assert_eq!(
            configuration(&s(&[
                "x",
                "--seed",
                "1",
                "--trace",
                "--only",
                "a",
                "--timeout",
                "9"
            ])),
            s(&["--trace", "--timeout", "9"])
        );
        assert_eq!(
            configuration(&s(&[
                "--include",
                "slow",
                "--exclude=x",
                "--max-cases",
                "1"
            ])),
            s(&["--max-cases", "1"])
        );
    }

    #[test]
    fn display_quotes_only_when_needed() {
        let c = RerunCommand {
            kind: RerunKind::Test,
            request: RunRequest::new("/p", ["test/x_test.exs", "--only", "test:test a b"]),
            seed: 1,
            note: None,
            test: None,
            selection: 3,
        };
        let d = c.display();
        if cfg!(windows) {
            assert_eq!(d, "mix test test/x_test.exs --only \"test:test a b\"");
        } else {
            assert_eq!(d, "mix test test/x_test.exs --only 'test:test a b'");
        }
    }
}

#[cfg(test)]
mod model_tests {
    use std::path::{Path, PathBuf};

    use ide_proc::ExitInfo;

    use crate::event::{
        DeclaredTest, Event, ModuleInfo, SuiteInfo, SuiteTimes, TestId, TestResult, TestState,
    };
    use crate::model::{Outcome, RunRequest, Status, TestRun};
    use crate::rerun::RerunKind;

    fn root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\proj")
        } else {
            PathBuf::from("/proj")
        }
    }

    fn suite(seed: u64, cwd: &Path) -> Event {
        Event::SuiteStarted(SuiteInfo {
            seed,
            max_cases: Some(8),
            max_failures: None,
            include: vec![],
            exclude: vec![],
            only_test_ids: None,
            trace: false,
            timeout: None,
            cwd: Some(cwd.to_owned()),
            app: None,
            test_location_relative_path: None,
            at_us: 0,
        })
    }

    fn id(module: &str, name: &str, file: &Path, line: u32) -> TestId {
        TestId {
            module: module.into(),
            name: name.into(),
            description: None,
            describe: None,
            file: Some(file.to_owned()),
            line: Some(line),
            test_type: Some("test".into()),
            async_: true,
            at_us: 0,
        }
    }

    fn finished(id: TestId, state: TestState) -> Event {
        Event::TestFinished(std::sync::Arc::new(TestResult {
            id,
            state,
            time_us: 10,
            tags: vec![],
            logs: String::new(),
            failures: vec![],
            formatted: None,
            truncated: vec![],
        }))
    }

    /// A run with: a.exs:3 failed, a.exs:7 passed, g.exs:5 three generated tests (2 failed).
    fn sample(args: &[&str]) -> TestRun {
        let r = root();
        let a = r.join("test").join("a_test.exs");
        let g = r.join("test").join("g_test.exs");
        let mut run = TestRun::new(7, RunRequest::new(&r, args.iter().copied()));
        run.apply(&suite(99, &r));
        run.apply(&finished(id("ATest", "test one", &a, 3), TestState::Failed));
        run.apply(&finished(id("ATest", "test two", &a, 7), TestState::Passed));
        for (n, st) in [
            ("test gen 1", TestState::Failed),
            ("test gen 2", TestState::Passed),
            ("test gen 3", TestState::Failed),
        ] {
            run.apply(&finished(id("GTest", n, &g, 5), st));
        }
        run.apply(&Event::SuiteFinished(SuiteTimes::default()));
        run
    }

    #[test]
    fn rerun_test_by_location_or_name() {
        let run = sample(&["--include", "slow", "--trace"]);
        let one = run
            .tests()
            .iter()
            .find(|t| t.key.name == "test one")
            .unwrap();
        let c = run.rerun_test(&one.key).unwrap();
        assert_eq!(c.kind, RerunKind::Test);
        assert_eq!(c.request.cwd, root());
        assert_eq!(
            c.request.args,
            ["test/a_test.exs:3", "--trace", "--seed", "99"]
        );
        let g = run
            .tests()
            .iter()
            .find(|t| t.key.name == "test gen 3")
            .unwrap();
        let c = run.rerun_test(&g.key).unwrap();
        assert_eq!(
            c.request.args,
            [
                "test/g_test.exs",
                "--only",
                "test:test gen 3",
                "--trace",
                "--seed",
                "99"
            ]
        );
    }

    #[test]
    fn rerun_selection_keeps_args_and_replaces_seed() {
        let run = sample(&["test/a_test.exs", "--seed", "5", "--max-failures=3"]);
        let c = run.rerun_selection().unwrap();
        assert_eq!(
            c.request.args,
            ["test/a_test.exs", "--max-failures=3", "--seed", "99"]
        );
        assert!(c.note.is_none());
        let run = sample(&["--failed"]);
        let c = run.rerun_selection().unwrap();
        assert_eq!(
            c.request.args,
            [
                "test/a_test.exs:3",
                "test/a_test.exs:7",
                "test/g_test.exs:5",
                "--seed",
                "99"
            ]
        );
        assert!(c.note.unwrap().contains("--failed"));
    }

    #[test]
    fn rerun_failed_uses_locations_and_says_when_siblings_run() {
        let run = sample(&["--exclude", "slow"]);
        let c = run.rerun_failed().unwrap();
        // Locations override --only, so the shared line is a location; gen 2 runs too.
        assert_eq!(
            c.request.args,
            ["test/a_test.exs:3", "test/g_test.exs:5", "--seed", "99"]
        );
        assert!(c.note.unwrap().contains("share a line"));

        // Only generated failures: selected by name.
        let r = root();
        let g = r.join("test").join("g_test.exs");
        let mut run = TestRun::new(1, RunRequest::new(&r, Vec::<String>::new()));
        run.apply(&suite(4, &r));
        run.apply(&finished(
            id("GTest", "test gen 1", &g, 5),
            TestState::Failed,
        ));
        run.apply(&finished(
            id("GTest", "test gen 2", &g, 5),
            TestState::Passed,
        ));
        let c = run.rerun_failed().unwrap();
        assert_eq!(
            c.request.args,
            [
                "test/g_test.exs",
                "--only",
                "test:test gen 1",
                "--seed",
                "4"
            ]
        );
        assert!(c.note.is_none());
    }

    #[test]
    fn outcomes_never_report_a_cancelled_or_unfinished_run_as_passed() {
        let mut ok = sample(&[]);
        let mut passing = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        passing.apply(&suite(1, &root()));
        passing.apply(&finished(
            id("ATest", "test a", &root().join("a.exs"), 1),
            TestState::Passed,
        ));
        passing.apply(&Event::SuiteFinished(SuiteTimes::default()));
        let mut cancelled = passing.clone();
        assert_eq!(passing.finish(ExitInfo::Code(0), false), Outcome::Passed);
        assert_eq!(
            cancelled.finish(ExitInfo::Code(0), true),
            Outcome::Cancelled
        );
        assert_eq!(ok.finish(ExitInfo::Code(2), false), Outcome::Failed);

        // Started but never finished: pending become not run, running interrupted.
        let mut partial = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        partial.apply(&suite(1, &root()));
        partial.apply(&Event::ModuleStarted(ModuleInfo {
            module: "ATest".into(),
            file: Some(root().join("a.exs")),
            setup_all: false,
            test_count: 2,
            tests: vec![
                DeclaredTest {
                    name: "test a".into(),
                    line: Some(1),
                    describe: None,
                },
                DeclaredTest {
                    name: "test b".into(),
                    line: Some(2),
                    describe: None,
                },
            ],
            truncated: false,
            at_us: 0,
        }));
        partial.apply(&Event::TestStarted(id(
            "ATest",
            "test a",
            &root().join("a.exs"),
            1,
        )));
        assert_eq!(
            partial.finish(ExitInfo::Signal(9), false),
            Outcome::Interrupted
        );
        let st: Vec<_> = partial.tests().iter().map(|t| t.status.clone()).collect();
        assert_eq!(st, [Status::Interrupted, Status::NotRun]);

        // Exit 0 without any suite: unknown, not a pass.
        let mut none = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        assert_eq!(none.finish(ExitInfo::Code(0), false), Outcome::NoEvents);
        let mut failed_start = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        assert_eq!(
            failed_start.finish(ExitInfo::Code(1), false),
            Outcome::StartupFailed
        );
    }

    /// A finished suite with one test: `state` for it, `extra` events before the suite's end.
    fn one(state: Option<TestState>, extra: &[Event]) -> TestRun {
        let a = root().join("a_test.exs");
        let mut run = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        run.apply(&suite(1, &root()));
        run.apply(&Event::TestStarted(id("ATest", "test a", &a, 1)));
        if let Some(st) = state {
            run.apply(&finished(id("ATest", "test a", &a, 1), st));
        }
        for e in extra {
            run.apply(e);
        }
        run.apply(&Event::SuiteFinished(SuiteTimes::default()));
        run
    }

    /// IEX-16, JB-29: `mix test file:line` whose line matches no test (stale after an edit)
    /// exits 0 with every test excluded. Nothing ran: not a pass.
    #[test]
    fn a_finished_suite_where_nothing_ran_is_not_a_pass() {
        let mut excluded = one(Some(TestState::Excluded("location".into())), &[]);
        assert_eq!(
            excluded.finish(ExitInfo::Code(0), false),
            Outcome::NothingRan
        );
        let mut skipped = one(Some(TestState::Skipped("due to skip tag".into())), &[]);
        assert_eq!(
            skipped.finish(ExitInfo::Code(0), false),
            Outcome::NothingRan
        );
        let mut empty = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        empty.apply(&suite(1, &root()));
        empty.apply(&Event::SuiteFinished(SuiteTimes::default()));
        assert_eq!(empty.finish(ExitInfo::Code(0), false), Outcome::NothingRan);
    }

    /// IEX-15, IEX-16: a test whose finish never arrived (the formatter could not encode it,
    /// or the frame was dropped), a state this host does not know, or a module whose
    /// `setup_all` failed with no test to mark invalid: the suite finished with status 0,
    /// but the run is not known to have passed.
    #[test]
    fn lost_unknown_or_module_failures_are_never_a_pass() {
        let mut lost = one(None, &[Event::FormatterError("boom".into())]);
        assert_eq!(lost.finish(ExitInfo::Code(0), false), Outcome::Incomplete);
        assert_eq!(lost.tests()[0].status, Status::Interrupted);

        let mut dropped = one(Some(TestState::Passed), &[]);
        dropped.lost_events = 1;
        assert_eq!(
            dropped.finish(ExitInfo::Code(0), false),
            Outcome::Incomplete
        );

        let mut unknown = one(Some(TestState::Unknown("{:weird, 1}".into())), &[]);
        assert_eq!(
            unknown.finish(ExitInfo::Code(0), false),
            Outcome::Incomplete
        );

        let mut setup_all = one(
            Some(TestState::Passed),
            &[Event::ModuleFinished(crate::event::ModuleResult {
                module: "BTest".into(),
                file: Some(root().join("b_test.exs")),
                state: "failed".into(),
                failures: vec![],
                formatted: Some("setup_all failed".into()),
                reason: None,
                at_us: 0,
            })],
        );
        assert_eq!(setup_all.finish(ExitInfo::Code(0), false), Outcome::Failed);

        // A plain pass is still a pass.
        let mut ok = one(Some(TestState::Passed), &[]);
        assert_eq!(ok.finish(ExitInfo::Code(0), false), Outcome::Passed);
    }

    /// JB-30: a test's console span is exact only when no other test ran beside it. Async
    /// tests that overlap are both marked not alone (the UI says the output may include
    /// other tests'); a test that ran by itself afterwards keeps its exact span.
    #[test]
    fn overlapping_tests_are_never_given_each_others_output_as_their_own() {
        let a = root().join("a_test.exs");
        let mut run = TestRun::new(1, RunRequest::new(root(), Vec::<String>::new()));
        run.apply(&suite(1, &root()));
        run.apply(&Event::TestStarted(id("ATest", "test a", &a, 1)));
        run.note_output(10);
        run.apply(&Event::TestStarted(id("BTest", "test b", &a, 9)));
        run.note_output(5);
        run.apply(&finished(id("ATest", "test a", &a, 1), TestState::Passed));
        run.note_output(3);
        run.apply(&finished(id("BTest", "test b", &a, 9), TestState::Passed));
        run.note_output(7);
        run.apply(&Event::TestStarted(id("CTest", "test c", &a, 20)));
        run.note_output(4);
        run.apply(&finished(id("CTest", "test c", &a, 20), TestState::Passed));
        let span = |name: &str| {
            run.tests()
                .iter()
                .find(|t| t.key.name == name)
                .and_then(|t| t.console)
                .unwrap()
        };
        let (sa, sb, sc) = (span("test a"), span("test b"), span("test c"));
        assert!(!sa.alone && !sb.alone, "{sa:?} {sb:?}");
        assert_eq!((sa.start, sa.end), (0, Some(15)));
        assert_eq!((sb.start, sb.end), (10, Some(18)));
        assert!(sc.alone, "{sc:?}");
        assert_eq!((sc.start, sc.end), (25, Some(29)));
    }
}
