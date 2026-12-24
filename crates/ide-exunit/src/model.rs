//! The test-run model: events from one `mix test` run folded into per-test results (spec
//! §8.6 TestCase/TestRun, §8.7 states).
//!
//! Invariants:
//! - A test is identified by suite, module and name (ExUnit names are unique per module);
//!   its [`TestKey`] adds file and line for reconciliation with the structural index (D-01).
//! - The run's [`Outcome`] is [`Outcome::Passed`] only if the run was not cancelled, at
//!   least one suite started, every suite finished, no test failed or was invalid, no
//!   module's `setup_all` failed, at least one test passed, no test's result was lost or
//!   unknown, and `mix test` exited with status 0. A cancelled run is never reported as
//!   passed (TE-02); a run where nothing ran or results were lost is never a pass either
//!   (ADR 1140).
//! - Tests still running when the run ends become [`Status::Interrupted`]; tests announced
//!   by their module but never started become [`Status::NotRun`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ide_index::{Interner, NameId};
use ide_proc::ExitInfo;

use crate::event::{
    Event, Failure, ModuleResult, SuiteInfo, SuiteTimes, TestResult, TestState, VmInfo,
};

/// What `mix test` was asked to do: the working directory and the arguments after
/// `mix test` (without the IDE's own `--formatter` flags).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RunRequest {
    /// Directory `mix test` runs in: the project root, an umbrella root or an umbrella app.
    pub cwd: PathBuf,
    /// Arguments after `mix test` (paths, locations, filters, `--seed`, …).
    pub args: Vec<String>,
}

impl RunRequest {
    /// A request for `mix test <args>` in `cwd`.
    pub fn new<I, S>(cwd: impl Into<PathBuf>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            cwd: cwd.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }
}

/// Identity of a test result (spec §8.6): module, name, file, line.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TestKey {
    /// Module (`LedgerTest`).
    pub module: String,
    /// ExUnit name (`"test formats amount"`).
    pub name: String,
    /// Absolute test file, as the test VM saw it.
    pub file: Option<PathBuf>,
    /// Line of the `test` macro.
    pub line: Option<u32>,
}

/// Status of one test in the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Announced by its module; not started yet.
    Pending,
    /// Started, not finished.
    Running,
    /// Passed.
    Passed,
    /// Failed.
    Failed,
    /// `@tag :skip`.
    Skipped(String),
    /// Excluded by a filter.
    Excluded(String),
    /// Its module's `setup_all` failed.
    Invalid(String),
    /// Was running when the run ended (cancel, crash, `--max-failures`).
    Interrupted,
    /// Announced but never started before the run ended.
    NotRun,
    /// A state this host does not know.
    Unknown(String),
}

/// One test of the run.
#[derive(Clone, Debug, PartialEq)]
pub struct TestRecord {
    /// Identity.
    pub key: TestKey,
    /// Index into [`TestRun::suites`].
    pub suite: usize,
    /// Enclosing `describe`.
    pub describe: Option<String>,
    /// Status.
    pub status: Status,
    /// The finished event (state, duration, tags, failures, logs), once finished. Shared
    /// with the event and the catalog (no copy).
    pub result: Option<Arc<TestResult>>,
    /// Which console bytes arrived while the test ran, once it started.
    pub console: Option<ConsoleSpan>,
}

/// The console bytes (offsets into the run's interleaved stdout and stderr, as counted by
/// [`TestRun::note_output`]) that arrived between the host receiving the test's start and
/// its finish.
///
/// Output and events travel on different channels (pipes and the framed socket), so this is
/// an approximation of what the test printed: with `alone == false` other tests ran at the
/// same time and the bytes may be theirs; bytes the test printed just before finishing can
/// arrive after `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsoleSpan {
    /// Offset when the start was received.
    pub start: u64,
    /// Offset when the finish was received (`None` while running, or interrupted).
    pub end: Option<u64>,
    /// No other test of the run was running at any point in between.
    pub alone: bool,
}

impl TestRecord {
    /// Failures, if it finished with any.
    pub fn failures(&self) -> &[Failure] {
        self.result.as_ref().map_or(&[], |r| &r.failures)
    }
}

/// One ExUnit suite: one per `mix test` run, or one per app when an umbrella runs from its
/// root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suite {
    /// What the formatter reported at the start (seed, filters, app).
    pub info: SuiteInfo,
    /// Directory the suite ran in (the app directory); test paths of reruns are relative to
    /// it.
    pub app_dir: PathBuf,
    /// Set when the suite finished.
    pub times: Option<SuiteTimes>,
    /// Set when the suite was aborted before finishing ([`Event::SuiteAborted`]).
    pub aborted: Option<String>,
}

/// How a finished run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every suite finished, nothing failed, exit status 0.
    Passed,
    /// Tests failed or were invalid, or `mix test` exited non-zero after its suites
    /// finished (e.g. `--warnings-as-errors`).
    Failed,
    /// The user cancelled the run.
    Cancelled,
    /// Compile or startup failure: the test VM exited before any suite started (project
    /// compile error, `test_helper.exs` failure, the VM did not boot —
    /// [`TestRun::connected`] tells which side failed), or a test file failed to compile
    /// or load (Mix shut the suite down: [`Suite::aborted`] is `":shutdown"`).
    StartupFailed,
    /// A suite started but did not finish (VM crash or halt, SIGQUIT).
    Interrupted,
    /// `mix test` exited 0 without the formatter ever reporting (it was not loaded);
    /// results unknown, not a pass.
    NoEvents,
    /// Every suite finished, but no test passed or failed: every test was excluded, skipped
    /// or not run (a `file:line` that no longer matches a test after an edit, a filter that
    /// selects nothing; `--only` then exits 1). Not a pass.
    NothingRan,
    /// Every suite finished with status 0, but the IDE's results are incomplete: a test's
    /// finish was lost ([`TestRun::lost_events`], [`TestRun::formatter_errors`]), so it ended
    /// [`Status::Interrupted`], or a test ended in a state this host does not know. Not a
    /// pass; the console has what ExUnit printed.
    Incomplete,
}

/// Counts by status.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Passed.
    pub passed: u32,
    /// Failed.
    pub failed: u32,
    /// Skipped.
    pub skipped: u32,
    /// Excluded.
    pub excluded: u32,
    /// Invalid.
    pub invalid: u32,
    /// Interrupted.
    pub interrupted: u32,
    /// Not run.
    pub not_run: u32,
    /// Still pending or running (non-zero only before the run ends).
    pub in_progress: u32,
    /// Ended in a state this host does not know.
    pub unknown: u32,
}

/// The model of one test run. Feed it with [`TestRun::apply`] and finish it with
/// [`TestRun::finish`]; [`crate::Run`] does both.
#[derive(Clone, Debug)]
pub struct TestRun {
    /// Run identity: the framed-channel session ID (random, unique per run).
    pub run_id: u64,
    /// What was run.
    pub request: RunRequest,
    /// The test VM, once it connected.
    pub vm: Option<VmInfo>,
    /// Whether the formatter connected at all.
    pub connected: bool,
    /// Suites, in start order.
    pub suites: Vec<Suite>,
    /// Modules whose `setup_all` failed or that were skipped.
    pub module_failures: Vec<ModuleResult>,
    /// `--max-failures` was reached.
    pub max_failures_reached: bool,
    /// Formatter-side encoding errors (lost events).
    pub formatter_errors: Vec<String>,
    /// Events lost in transit (DROPPED markers) or undecodable.
    pub lost_events: u64,
    /// Exit status of `mix test`, once it exited.
    pub exit: Option<ExitInfo>,
    /// Final outcome, once finished.
    pub outcome: Option<Outcome>,
    tests: Vec<TestRecord>,
    names: Interner,
    index: HashMap<(u32, NameId, NameId), usize>,
    running: Vec<usize>,
    console_offset: u64,
}

impl TestRun {
    /// An empty run for `request`.
    pub fn new(run_id: u64, request: RunRequest) -> Self {
        Self {
            run_id,
            request,
            vm: None,
            connected: false,
            suites: Vec::new(),
            module_failures: Vec::new(),
            max_failures_reached: false,
            formatter_errors: Vec::new(),
            lost_events: 0,
            exit: None,
            outcome: None,
            tests: Vec::new(),
            names: Interner::new(),
            index: HashMap::new(),
            running: Vec::new(),
            console_offset: 0,
        }
    }

    /// All tests, in the order the run first saw them.
    pub fn tests(&self) -> &[TestRecord] {
        &self.tests
    }

    /// The test with `module` and `name` in suite `suite`.
    pub fn find(&self, suite: usize, module: &str, name: &str) -> Option<&TestRecord> {
        let k = (suite as u32, self.names.get(module)?, self.names.get(name)?);
        self.index.get(&k).map(|&i| &self.tests[i])
    }

    /// Index into [`TestRun::tests`] of the test with `module` and `name` in suite `suite`.
    pub fn find_index(&self, suite: usize, module: &str, name: &str) -> Option<usize> {
        let k = (suite as u32, self.names.get(module)?, self.names.get(name)?);
        self.index.get(&k).copied()
    }

    /// The test with this key (any suite).
    pub fn get(&self, key: &TestKey) -> Option<&TestRecord> {
        self.tests.iter().find(|t| &t.key == key)
    }

    /// Failed and invalid tests, in run order.
    pub fn failed(&self) -> impl Iterator<Item = &TestRecord> {
        self.tests
            .iter()
            .filter(|t| matches!(t.status, Status::Failed | Status::Invalid(_)))
    }

    /// The seed of suite `suite`.
    pub fn seed(&self, suite: usize) -> Option<u64> {
        self.suites.get(suite).map(|s| s.info.seed)
    }

    /// Counts by status.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for t in &self.tests {
            match t.status {
                Status::Passed => c.passed += 1,
                Status::Failed => c.failed += 1,
                Status::Skipped(_) => c.skipped += 1,
                Status::Excluded(_) => c.excluded += 1,
                Status::Invalid(_) => c.invalid += 1,
                Status::Interrupted => c.interrupted += 1,
                Status::NotRun => c.not_run += 1,
                Status::Pending | Status::Running => c.in_progress += 1,
                Status::Unknown(_) => c.unknown += 1,
            }
        }
        c
    }

    /// Folds one event into the model. For a test the run already knows, this allocates
    /// nothing: names are looked up interned, and a finished result is shared, not copied.
    pub fn apply(&mut self, event: &Event) {
        match event {
            Event::VmStarted(vm) => {
                self.connected = true;
                self.vm = Some(vm.clone());
            }
            Event::SuiteStarted(info) => {
                self.connected = true;
                let app_dir = info.cwd.clone().unwrap_or_else(|| self.request.cwd.clone());
                self.suites.push(Suite {
                    info: info.clone(),
                    app_dir,
                    times: None,
                    aborted: None,
                });
            }
            Event::SuiteFinished(times) => {
                if let Some(s) = self.suites.last_mut() {
                    s.times = Some(*times);
                }
            }
            Event::ModuleStarted(m) => {
                for d in &m.tests {
                    let i = self.upsert(&m.module, &d.name, m.file.as_deref(), d.line);
                    let t = &mut self.tests[i];
                    if t.describe.is_none() {
                        t.describe = d.describe.clone();
                    }
                }
            }
            Event::ModuleFinished(m) => {
                if m.state != "ok" {
                    self.module_failures.push(m.clone());
                }
            }
            Event::TestStarted(id) => {
                let i = self.upsert(&id.module, &id.name, id.file.as_deref(), id.line);
                let at = self.console_offset;
                let alone = self.running.is_empty();
                for &r in &self.running {
                    if let Some(c) = &mut self.tests[r].console {
                        c.alone = false;
                    }
                }
                self.running.push(i);
                let t = &mut self.tests[i];
                set_describe(&mut t.describe, id.describe.as_deref());
                t.status = Status::Running;
                t.console = Some(ConsoleSpan {
                    start: at,
                    end: None,
                    alone,
                });
            }
            Event::TestFinished(r) => {
                let i = self.upsert(&r.id.module, &r.id.name, r.id.file.as_deref(), r.id.line);
                if let Some(p) = self.running.iter().position(|&x| x == i) {
                    self.running.swap_remove(p);
                }
                let at = self.console_offset;
                let t = &mut self.tests[i];
                set_describe(&mut t.describe, r.id.describe.as_deref());
                t.status = match &r.state {
                    TestState::Passed => Status::Passed,
                    TestState::Failed => Status::Failed,
                    TestState::Skipped(s) => Status::Skipped(s.clone()),
                    TestState::Excluded(s) => Status::Excluded(s.clone()),
                    TestState::Invalid(s) => Status::Invalid(s.clone()),
                    TestState::Unknown(s) => Status::Unknown(s.clone()),
                };
                if let Some(c) = &mut t.console {
                    c.end = Some(at);
                }
                t.result = Some(Arc::clone(r));
            }
            Event::SuiteAborted(reason) => {
                if let Some(s) = self.suites.last_mut() {
                    s.aborted = Some(reason.clone());
                }
            }
            Event::MaxFailuresReached => self.max_failures_reached = true,
            Event::Sigquit(_) => {}
            Event::FormatterError(e) => {
                self.lost_events += 1;
                self.formatter_errors.push(e.clone());
            }
            Event::Unknown(_) => {}
        }
    }

    /// Notes `len` bytes of console output (stdout and stderr, in arrival order), so tests
    /// can say which part of the console was written while they ran ([`ConsoleSpan`]).
    /// [`crate::Run`] calls it for every chunk.
    pub fn note_output(&mut self, len: usize) {
        self.console_offset += len as u64;
    }

    /// Console bytes noted so far.
    pub fn console_len(&self) -> u64 {
        self.console_offset
    }

    /// Index of the test `module`/`name` in the current suite, inserting it if new; takes
    /// file and line from the newer report. Allocates only for a new test or a changed file.
    fn upsert(
        &mut self,
        module: &str,
        name: &str,
        file: Option<&Path>,
        line: Option<u32>,
    ) -> usize {
        let suite = self.suites.len().saturating_sub(1) as u32;
        let key = match (self.names.get(module), self.names.get(name)) {
            (Some(m), Some(n)) => Some((suite, m, n)),
            _ => None,
        };
        if let Some(k) = key
            && let Some(&i) = self.index.get(&k)
        {
            let t = &mut self.tests[i];
            if let Some(f) = file
                && t.key.file.as_deref() != Some(f)
            {
                t.key.file = Some(f.to_owned());
            }
            if line.is_some() {
                t.key.line = line;
            }
            return i;
        }
        let k = (suite, self.names.intern(module), self.names.intern(name));
        let i = self.tests.len();
        self.tests.push(TestRecord {
            key: TestKey {
                module: module.to_owned(),
                name: name.to_owned(),
                file: file.map(Path::to_owned),
                line,
            },
            suite: suite as usize,
            describe: None,
            status: Status::Pending,
            result: None,
            console: None,
        });
        self.index.insert(k, i);
        i
    }

    /// Ends the run: `exit` is how `mix test` exited, `cancelled` whether the user stopped
    /// it. Sets [`TestRun::outcome`] and converts unfinished tests (module invariants).
    pub fn finish(&mut self, exit: ExitInfo, cancelled: bool) -> Outcome {
        self.running.clear();
        for t in &mut self.tests {
            t.status = match t.status {
                Status::Running => Status::Interrupted,
                Status::Pending => Status::NotRun,
                ref s => s.clone(),
            };
        }
        let all_finished = self.suites.iter().all(|s| s.times.is_some());
        let c = self.counts();
        let outcome = if cancelled {
            Outcome::Cancelled
        } else if self.suites.is_empty() {
            if exit_ok(exit) {
                // Exited 0 without a suite: the formatter did not load (not connected), or
                // `mix test` found no test files. Nothing is known to pass.
                Outcome::NoEvents
            } else {
                Outcome::StartupFailed
            }
        } else if !all_finished {
            let load_failed = self
                .suites
                .iter()
                .any(|s| s.times.is_none() && s.aborted.as_deref() == Some(":shutdown"));
            if load_failed && !exit_ok(exit) {
                Outcome::StartupFailed
            } else {
                Outcome::Interrupted
            }
        } else if c.failed > 0
            || c.invalid > 0
            || self.module_failures.iter().any(|m| m.state == "failed")
        {
            Outcome::Failed
        } else if !exit_ok(exit)
            && c.passed == 0
            && c.interrupted == 0
            && c.unknown == 0
            && self.lost_events == 0
            && self.formatter_errors.is_empty()
        {
            // `--only` that matched nothing exits 1 ("no test was executed"): nothing ran,
            // and saying "failed" with no failure would point nowhere (ADR 1160).
            Outcome::NothingRan
        } else if !exit_ok(exit) {
            Outcome::Failed
        } else if c.interrupted > 0
            || c.unknown > 0
            || self.lost_events > 0
            || !self.formatter_errors.is_empty()
        {
            // A finish that never arrived is not a pass (IEX-15, ADR 1140).
            Outcome::Incomplete
        } else if c.passed == 0 {
            // Every test excluded, skipped or not run (IEX-16, JB-29, ADR 1140).
            Outcome::NothingRan
        } else {
            Outcome::Passed
        };
        self.exit = Some(exit);
        self.outcome = Some(outcome);
        outcome
    }

    /// The test file of `t` relative to its suite's app directory, with `/` separators
    /// (what `mix test` accepts as a location on every OS).
    pub fn relative_file(&self, t: &TestRecord) -> Option<String> {
        let file = t.key.file.as_deref()?;
        let base = self.suites.get(t.suite).map(|s| s.app_dir.as_path());
        Some(relative_slash(file, base))
    }
}

fn set_describe(slot: &mut Option<String>, describe: Option<&str>) {
    if slot.as_deref() != describe {
        *slot = describe.map(str::to_owned);
    }
}

/// Exit status 0.
pub(crate) fn exit_ok(exit: ExitInfo) -> bool {
    matches!(exit, ExitInfo::Code(0))
}

/// `file` relative to `base` if it is under it, else `file`; `/` separators.
pub(crate) fn relative_slash(file: &Path, base: Option<&Path>) -> String {
    let rel = base.and_then(|b| file.strip_prefix(b).ok()).unwrap_or(file);
    let mut s = String::new();
    for (i, c) in rel.components().enumerate() {
        use std::path::Component;
        match c {
            Component::Prefix(p) => s.push_str(&p.as_os_str().to_string_lossy()),
            Component::RootDir => s.push('/'),
            other => {
                if i > 0 && !s.ends_with('/') {
                    s.push('/');
                }
                s.push_str(&other.as_os_str().to_string_lossy());
            }
        }
    }
    s
}
