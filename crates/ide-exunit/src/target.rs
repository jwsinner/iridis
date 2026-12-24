//! Run targets → exact `mix test` commands (ticket D-02, spec TE-02, §8.7; ADR 0253).
//!
//! [`Catalog::command`] turns what the user clicked (suite, app, file, line, a node of the
//! tree, failed only) into a [`TargetCommand`]: the directory to run in (the file's app in an
//! umbrella, so paths are relative to it as Mix expects) and the arguments after `mix test`.
//!
//! Selection rules, from ExUnit's location filter (`ExUnit.Filters`, Elixir 1.19/1.20,
//! Apache-2.0; behaviour only): `file:line` selects, in **each module of the file**, the
//! test at that line or the closest one before it, or every test of the `describe` that
//! starts at that line. So a location is exact only when the file has one test module; with
//! several, a test is selected by name (`file --only test:<name>`), a describe by
//! `--only describe:<name>` and a module by `--only module:<Name>`. Locations replace every
//! `--only`/`--include`/`--exclude` filter (ADR 0094), so a command never mixes the two
//! forms: failed-only falls back to locations with a note when it has to.

use std::path::PathBuf;

use crate::catalog::{AppId, Catalog, FileId, NodeId, NodeKind};
use crate::model::{RunRequest, relative_slash};
use crate::rerun::{MAX_EXPLICIT_LOCATIONS, RerunCommand, RerunKind, display_mix_test};

/// What to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Every test: `mix test` at the project root (an umbrella root runs every app).
    Suite,
    /// One umbrella application (its directory).
    App(AppId),
    /// One test file.
    File(FileId),
    /// `file:line` as Mix interprets it (the test or describe at or before the line).
    Line(FileId, u32),
    /// A node of the tree: module, describe, test, or a generator placeholder.
    Node(NodeId),
    /// The catalog's current failures (failed and invalid), as explicit locations.
    FailedOnly,
}

/// A command for a [`Target`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetCommand {
    /// What it runs.
    pub target: Target,
    /// Directory and arguments after `mix test`; pass to [`crate::ExUnitRunner::start`] or
    /// [`crate::TestJob::start`].
    pub request: RunRequest,
    /// The application it runs in, when it is one app.
    pub app: Option<AppId>,
    /// Set when the command selects more than the target (with the reason).
    pub note: Option<String>,
}

impl TargetCommand {
    /// The command as a user would type it in [`RunRequest::cwd`]: `mix test …`.
    pub fn display(&self) -> String {
        display_mix_test(&self.request.args)
    }
}

/// Why a target has no command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetError {
    /// The node was removed.
    Gone,
    /// The node has no file (an unmapped runtime test): it can only run with its module's
    /// file or the suite.
    NoLocation,
    /// Failed only, but nothing failed.
    NothingFailed,
}

impl std::fmt::Display for TargetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            TargetError::Gone => "this test is no longer in the project",
            TargetError::NoLocation => {
                "the run did not report this test's file: run its module or the suite"
            }
            TargetError::NothingFailed => "no test is failing",
        })
    }
}

impl std::error::Error for TargetError {}

/// How one node is selected, relative to some directory.
enum Pick {
    Location(String),
    Filter { file: String, filter: String },
}

impl Catalog {
    /// The command for `target`. See the module docs for the selection rules.
    pub fn command(&self, target: Target) -> Result<TargetCommand, TargetError> {
        let (cwd, app, args, note) = match target {
            Target::Suite => (self.root().to_owned(), None, Vec::new(), None),
            Target::App(a) => (self.app(a).dir.clone(), Some(a), Vec::new(), None),
            Target::File(f) => {
                let fe = self.file(f);
                (
                    self.app(fe.app).dir.clone(),
                    Some(fe.app),
                    vec![fe.rel.clone()],
                    None,
                )
            }
            Target::Line(f, l) => {
                let fe = self.file(f);
                let note = (self.test_modules_in(f) > 1).then(|| {
                    "this file has several test modules: Mix runs the test at or before \
                     this line in each of them"
                        .to_owned()
                });
                (
                    self.app(fe.app).dir.clone(),
                    Some(fe.app),
                    vec![format!("{}:{l}", fe.rel)],
                    note,
                )
            }
            Target::Node(n) => {
                let node = self.node(n);
                if !node.alive {
                    return Err(TargetError::Gone);
                }
                let f = node.file().ok_or(TargetError::NoLocation)?;
                let app = self.file(f).app;
                let dir = self.app(app).dir.clone();
                let (pick, note) = self.pick(n, &dir)?;
                let args = match pick {
                    Pick::Location(l) => vec![l],
                    Pick::Filter { file, filter } => vec![file, "--only".to_owned(), filter],
                };
                (dir, Some(app), args, note)
            }
            Target::FailedOnly => return self.failed_only(),
        };
        Ok(TargetCommand {
            target,
            request: RunRequest { cwd, args },
            app,
            note,
        })
    }

    /// Alive module nodes in `f` that have tests.
    fn test_modules_in(&self, f: FileId) -> usize {
        self.nodes()
            .iter()
            .filter(|n| n.alive && n.kind == NodeKind::Module && n.file() == Some(f))
            .count()
    }

    /// How to select node `n`, paths relative to `base`.
    fn pick(
        &self,
        n: NodeId,
        base: &std::path::Path,
    ) -> Result<(Pick, Option<String>), TargetError> {
        let node = self.node(n);
        let f = node.file().ok_or(TargetError::NoLocation)?;
        let file = relative_slash(&self.file(f).path, Some(base));
        let single = self.test_modules_in(f) <= 1;
        let module = self.str(node.module);
        Ok(match node.kind {
            // Always a filter: a module is an explicit selection, so like a test or describe
            // location it overrides `test_helper.exs` excludes (a plain path would not).
            NodeKind::Module => (
                Pick::Filter {
                    file,
                    filter: format!("module:{module}"),
                },
                None,
            ),
            NodeKind::Describe => match node.line() {
                Some(l) if single => (Pick::Location(format!("{file}:{l}")), None),
                _ => (
                    Pick::Filter {
                        file,
                        filter: format!("describe:{}", self.str(node.name)),
                    },
                    None,
                ),
            },
            NodeKind::Doctest => (
                Pick::Filter {
                    file,
                    filter: format!("doctest:{}", doctest_module(self.str(node.label))),
                },
                None,
            ),
            NodeKind::Generated => match node.line() {
                Some(l) => (
                    Pick::Location(format!("{file}:{l}")),
                    (!single).then(|| {
                        "this file has several test modules: Mix runs the test at or before \
                         this line in each of them"
                            .to_owned()
                    }),
                ),
                None => return Err(TargetError::NoLocation),
            },
            NodeKind::Test => {
                let line = node.line();
                // Tests generated at one line (a comprehension) share it, also those no run
                // has reported yet.
                let shared = node.generator.is_some()
                    || line.is_some_and(|l| {
                        self.nodes().iter().any(|o| {
                            o.alive
                                && o.is_test()
                                && o.file() == Some(f)
                                && o.line() == Some(l)
                                && o.name != node.name
                        })
                    });
                let by_name = Pick::Filter {
                    file: file.clone(),
                    filter: format!("test:{}", self.str(node.name)),
                };
                match line {
                    Some(l) if single && !shared => (Pick::Location(format!("{file}:{l}")), None),
                    _ if single => (by_name, None),
                    // Several modules: a name filter is exact unless another module of the
                    // file has a test of the same name (ELS-08, ADR 1141). Then the location
                    // is exact if no other module has a test at or before it (Mix picks the
                    // closest test before the line in each module).
                    _ if !self.same_name_elsewhere(n, f) => (by_name, None),
                    Some(l) if !shared && !self.other_module_test_at_or_before(n, f, l) => {
                        (Pick::Location(format!("{file}:{l}")), None)
                    }
                    _ => (
                        by_name,
                        Some(
                            "another module in this file has a test with the same name: both run"
                                .to_owned(),
                        ),
                    ),
                }
            }
        })
    }

    /// Whether a test of another module in file `f` has the name of test `n`.
    fn same_name_elsewhere(&self, n: NodeId, f: FileId) -> bool {
        let node = self.node(n);
        self.nodes().iter().any(|o| {
            o.alive
                && o.is_test()
                && o.file() == Some(f)
                && o.name == node.name
                && o.module != node.module
        })
    }

    /// Whether a test of another module in file `f` is at or before line `l`.
    fn other_module_test_at_or_before(&self, n: NodeId, f: FileId, l: u32) -> bool {
        let node = self.node(n);
        self.nodes().iter().any(|o| {
            o.alive
                && o.is_test()
                && o.file() == Some(f)
                && o.module != node.module
                && o.line().is_some_and(|ol| ol <= l)
        })
    }

    /// A **Rerun test** command of an earlier run ([`crate::TestRun::rerun_test`]) against
    /// the sources as the catalog knows them now (JB-29, ADR 1141): when an edit moved the
    /// test, the location follows it; when its line is now shared, it is selected by name.
    /// The seed and configuration flags are kept. `Err(Gone)` when the test's file is in the
    /// catalog but the test is not (renamed or removed): running the old location would
    /// run some other test. Other commands, and tests the catalog cannot place (no file,
    /// not discovered), are returned unchanged.
    pub fn relocate(&self, cmd: &RerunCommand) -> Result<RerunCommand, TargetError> {
        let (Some(key), RerunKind::Test) = (cmd.test.as_ref(), cmd.kind) else {
            return Ok(cmd.clone());
        };
        let Some(app) = self.app_of(&cmd.request.cwd) else {
            return Ok(cmd.clone());
        };
        let Some(n) = self.find_test(app, &key.module, &key.name) else {
            let known = key
                .file
                .as_deref()
                .and_then(|f| self.file_id(f))
                .is_some_and(|f| self.test_modules_in(f) > 0);
            return if known {
                Err(TargetError::Gone)
            } else {
                Ok(cmd.clone())
            };
        };
        if self.node(n).file().is_none() {
            return Ok(cmd.clone());
        }
        let (pick, note) = self.pick(n, &cmd.request.cwd)?;
        let mut args = match pick {
            Pick::Location(l) => vec![l],
            Pick::Filter { file, filter } => vec![file, "--only".to_owned(), filter],
        };
        let selection = args.len();
        args.extend(
            cmd.request
                .args
                .iter()
                .skip(cmd.selection.min(cmd.request.args.len()))
                .cloned(),
        );
        Ok(RerunCommand {
            request: RunRequest {
                cwd: cmd.request.cwd.clone(),
                args,
            },
            note: note.or_else(|| cmd.note.clone()),
            selection,
            ..cmd.clone()
        })
    }

    /// Failed only: one command for every current failure. From the app directory when all
    /// are in one app, else from the root with root-relative paths (Mix routes
    /// `apps/<app>/…` to each app).
    fn failed_only(&self) -> Result<TargetCommand, TargetError> {
        let failed: Vec<NodeId> = self
            .failures()
            .filter(|&n| self.node(n).file().is_some())
            .collect();
        if failed.is_empty() {
            return Err(TargetError::NothingFailed);
        }
        let first_app = self.node(failed[0]).app;
        let one_app = failed.iter().all(|&n| self.node(n).app == first_app);
        let (cwd, app): (PathBuf, Option<AppId>) = if one_app {
            (self.app(first_app).dir.clone(), Some(first_app))
        } else {
            (self.root().to_owned(), None)
        };
        let mut picks = Vec::with_capacity(failed.len());
        let mut pick_note = None;
        for &n in &failed {
            let (p, note) = self.pick(n, &cwd)?;
            pick_note = pick_note.or(note);
            picks.push(p);
        }
        let any_location = picks.iter().any(|p| matches!(p, Pick::Location(_)));
        let any_filter = picks.iter().any(|p| matches!(p, Pick::Filter { .. }));
        let mut args: Vec<String> = Vec::new();
        let mut note = None;
        if failed.len() > MAX_EXPLICIT_LOCATIONS {
            args.push("--failed".to_owned());
            note = Some(format!(
                "{} failures: too many to list, so this uses `mix test --failed` (the failures \
                 of the most recent run in this project)",
                failed.len()
            ));
        } else if any_location && any_filter {
            // Locations replace filters: select the filtered ones by their line too.
            let mut extra = 0;
            for (&n, p) in failed.iter().zip(picks) {
                let loc = match p {
                    Pick::Location(l) => l,
                    Pick::Filter { file, .. } => {
                        extra += 1;
                        match self.node(n).line() {
                            Some(l) => format!("{file}:{l}"),
                            None => file,
                        }
                    }
                };
                if !args.contains(&loc) {
                    args.push(loc);
                }
            }
            note = Some(format!(
                "{extra} failed test(s) share a line or a file with other tests; those run too"
            ));
        } else {
            let mut files = Vec::new();
            let mut filters = Vec::new();
            for p in picks {
                match p {
                    Pick::Location(l) => {
                        if !args.contains(&l) {
                            args.push(l);
                        }
                    }
                    Pick::Filter { file, filter } => {
                        if !files.contains(&file) {
                            files.push(file);
                        }
                        filters.push(filter);
                    }
                }
            }
            args.extend(files);
            for f in filters {
                args.push("--only".to_owned());
                args.push(f);
            }
        }
        Ok(TargetCommand {
            target: Target::FailedOnly,
            request: RunRequest { cwd, args },
            app,
            note: note.or(pick_note),
        })
    }
}

/// The module of a doctest declaration's label (`SampleBank, import: true` → `SampleBank`).
fn doctest_module(label: &str) -> &str {
    label
        .split(',')
        .next()
        .unwrap_or(label)
        .trim()
        .trim_start_matches('(')
        .trim()
}
