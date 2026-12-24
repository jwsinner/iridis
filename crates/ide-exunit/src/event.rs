//! The Iridis ExUnit protocol: events the formatter (`formatter/`) sends over the framed
//! channel, and their decoding (ADR 0091).
//!
//! Protocol ID [`PROTOCOL_ID`], version [`PROTOCOL_VERSION`], payloads in Erlang external
//! term format ([`Encoding::ETF`](ide_runtime::channel::Encoding::ETF), ADR 0090). Each
//! EVENT frame's `method` is one of the [`method`] constants; its payload is a map with atom
//! keys. Decoding is lenient: unknown keys are ignored and missing optional keys become
//! `None`, so the formatter can add fields within a protocol version (an added field is
//! not a version bump; a changed meaning is).

use std::path::PathBuf;
use std::sync::Arc;

use crate::etf::{self, EtfError, Term};

/// Application protocol ID announced in HELLO (1 = ExUnit; the runtime helper uses 2).
pub const PROTOCOL_ID: u16 = 1;
/// Protocol version this host speaks.
pub const PROTOCOL_VERSION: u16 = 1;
/// Environment-variable prefix of the channel (`IRIDIS_EXUNIT_PORT`, `IRIDIS_EXUNIT_TOKEN`).
pub const ENV_PREFIX: &str = "IRIDIS_EXUNIT";

/// Event method numbers (the frame's `method` field).
pub mod method {
    /// The test VM booted and connected (before Mix compiles the project).
    pub const VM_STARTED: u16 = 1;
    /// A suite started (one per app in an umbrella run from the root).
    pub const SUITE_STARTED: u16 = 2;
    /// The suite finished.
    pub const SUITE_FINISHED: u16 = 3;
    /// A test module started.
    pub const MODULE_STARTED: u16 = 4;
    /// A test module finished (carries `setup_all` failures).
    pub const MODULE_FINISHED: u16 = 5;
    /// A test started.
    pub const TEST_STARTED: u16 = 6;
    /// A test finished.
    pub const TEST_FINISHED: u16 = 7;
    /// `--max-failures` was reached; remaining tests do not run.
    pub const MAX_FAILURES_REACHED: u16 = 8;
    /// The VM got SIGQUIT (Ctrl+\); the run is aborting.
    pub const SIGQUIT: u16 = 9;
    /// The formatter failed to encode an event (a formatter bug; the event is lost).
    pub const FORMATTER_ERROR: u16 = 10;
    /// The suite's formatter died before the suite finished. Reason `":shutdown"`: Mix
    /// stopped the runner because a test file failed to compile or load.
    pub const SUITE_ABORTED: u16 = 11;
}

/// One decoded event.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// [`method::VM_STARTED`].
    VmStarted(VmInfo),
    /// [`method::SUITE_STARTED`].
    SuiteStarted(SuiteInfo),
    /// [`method::SUITE_FINISHED`].
    SuiteFinished(SuiteTimes),
    /// [`method::MODULE_STARTED`].
    ModuleStarted(ModuleInfo),
    /// [`method::MODULE_FINISHED`].
    ModuleFinished(ModuleResult),
    /// [`method::TEST_STARTED`].
    TestStarted(TestId),
    /// [`method::TEST_FINISHED`]. Shared (`Arc`) so the run model and the catalog keep the
    /// result without copying it.
    TestFinished(Arc<TestResult>),
    /// [`method::MAX_FAILURES_REACHED`].
    MaxFailuresReached,
    /// [`method::SIGQUIT`]: the tests that were running.
    Sigquit(Vec<TestId>),
    /// [`method::FORMATTER_ERROR`].
    FormatterError(String),
    /// [`method::SUITE_ABORTED`]: the reason, inspected (`":shutdown"`).
    SuiteAborted(String),
    /// A method this host does not know (a newer formatter); ignored.
    Unknown(u16),
}

/// Why a payload could not be turned into an [`Event`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Not valid external term format.
    Etf(EtfError),
    /// A required field is missing or has the wrong type.
    Field(&'static str),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Etf(e) => write!(f, "bad event payload: {e}"),
            Self::Field(name) => write!(f, "bad event payload: field `{name}`"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl From<EtfError> for DecodeError {
    fn from(e: EtfError) -> Self {
        Self::Etf(e)
    }
}

/// [`Event::VmStarted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmInfo {
    /// Elixir version (`System.version()`).
    pub elixir: String,
    /// OTP release (major).
    pub otp: String,
    /// OS process ID of the VM.
    pub os_pid: String,
    /// Wall clock at the formatter, µs since the Unix epoch.
    pub at_us: i64,
}

/// [`Event::SuiteStarted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteInfo {
    /// The ExUnit seed (`0` disables randomization).
    pub seed: u64,
    /// `max_cases`.
    pub max_cases: Option<u32>,
    /// `max_failures`, as ExUnit shows it (`:infinity` or a number).
    pub max_failures: Option<String>,
    /// Include filters, `key:value` as on the command line.
    pub include: Vec<String>,
    /// Exclude filters.
    pub exclude: Vec<String>,
    /// Number of test IDs selected by `--failed`, if that was used.
    pub only_test_ids: Option<u64>,
    /// `--trace`.
    pub trace: bool,
    /// Per-test timeout as ExUnit shows it.
    pub timeout: Option<String>,
    /// The VM's working directory for this suite: the app directory (Mix changes into each
    /// app of an umbrella).
    pub cwd: Option<PathBuf>,
    /// The Mix app, if known.
    pub app: Option<String>,
    /// `apps/<app>` when an umbrella ran from its root.
    pub test_location_relative_path: Option<String>,
    /// Wall clock at the formatter, µs since the Unix epoch.
    pub at_us: i64,
}

/// [`Event::SuiteFinished`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SuiteTimes {
    /// Run time, µs.
    pub run_us: Option<u64>,
    /// Time running async modules, µs.
    pub async_us: Option<u64>,
    /// Time loading test files, µs.
    pub load_us: Option<u64>,
    /// Wall clock at the formatter, µs since the Unix epoch.
    pub at_us: i64,
}

/// A test declared in a module (from [`Event::ModuleStarted`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeclaredTest {
    /// Test name (`"test adds money"`).
    pub name: String,
    /// Line of the `test` macro.
    pub line: Option<u32>,
    /// Enclosing `describe`, if any.
    pub describe: Option<String>,
}

/// [`Event::ModuleStarted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleInfo {
    /// Module, as Elixir prints it (`SampleBankTest`).
    pub module: String,
    /// Absolute path of its file.
    pub file: Option<PathBuf>,
    /// Whether it has `setup_all`.
    pub setup_all: bool,
    /// Number of tests in the module.
    pub test_count: u32,
    /// The tests (at most 2,000; `truncated` says if there were more).
    pub tests: Vec<DeclaredTest>,
    /// Whether `tests` was cut.
    pub truncated: bool,
    /// Wall clock at the formatter, µs since the Unix epoch.
    pub at_us: i64,
}

/// [`Event::ModuleFinished`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleResult {
    /// Module.
    pub module: String,
    /// File.
    pub file: Option<PathBuf>,
    /// `"ok"`, `"failed"` (setup_all failed: its tests are invalid) or `"skipped"`.
    pub state: String,
    /// `setup_all` failures.
    pub failures: Vec<Failure>,
    /// ExUnit's formatted text of the failure.
    pub formatted: Option<String>,
    /// Skip reason.
    pub reason: Option<String>,
    /// Wall clock at the formatter, µs since the Unix epoch.
    pub at_us: i64,
}

/// Test identity as the formatter reports it (spec §8.6 TestCase: app + module + test).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestId {
    /// Module (`LedgerTest`).
    pub module: String,
    /// Name, exactly as ExUnit stores it (`"test formats amount"`, `"doctest Ledger.total/1
    /// (1)"`): unique within the module, usable with `--only test:<name>`.
    pub name: String,
    /// Untruncated name, if ExUnit has one (Elixir ≥ 1.20 stores it separately).
    pub description: Option<String>,
    /// Enclosing `describe`.
    pub describe: Option<String>,
    /// Absolute path of the test file.
    pub file: Option<PathBuf>,
    /// Line of the `test` macro.
    pub line: Option<u32>,
    /// `"test"`, `"doctest"`, …
    pub test_type: Option<String>,
    /// Whether the module is async.
    pub async_: bool,
    /// Wall clock at the formatter, µs since the Unix epoch.
    pub at_us: i64,
}

/// Final state of a test (spec §8.7's distinctions that ExUnit reports).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TestState {
    /// Passed.
    Passed,
    /// Failed; see [`TestResult::failures`].
    Failed,
    /// `@tag :skip`; the reason.
    Skipped(String),
    /// Excluded by a filter; the reason.
    Excluded(String),
    /// Its module's `setup_all` failed.
    Invalid(String),
    /// A state this host does not know.
    Unknown(String),
}

/// [`Event::TestFinished`].
#[derive(Clone, Debug, PartialEq)]
pub struct TestResult {
    /// Identity.
    pub id: TestId,
    /// Final state.
    pub state: TestState,
    /// Duration, µs.
    pub time_us: u64,
    /// User tags (internal ExUnit tags removed), inspected and bounded.
    pub tags: Vec<(String, String)>,
    /// Captured logs (`capture_log: true`), the last 64 KiB.
    pub logs: String,
    /// Failures, at most 8.
    pub failures: Vec<Failure>,
    /// ExUnit's canonical formatted failure (`ExUnit.Formatter.format_test_failure`), plain
    /// text, at most 16 KiB. Shown when the assertion shape is not recognized (W2).
    pub formatted: Option<String>,
    /// Fields the formatter cut to stay within its bounds.
    pub truncated: Vec<String>,
}

/// One failure of a test or `setup_all`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// `error`, `exit`, `throw`, `EXIT`.
    pub kind: String,
    /// Exception module (`ExUnit.AssertionError`, `RuntimeError`), for `error`.
    pub exception: Option<String>,
    /// Exception message, or the inspected thrown/exit value.
    pub message: Option<String>,
    /// Structured assertion data when the failure is an `ExUnit.AssertionError`.
    pub assertion: Option<Assertion>,
    /// Stack frames, at most 32.
    pub stacktrace: Vec<Frame>,
}

/// Structured `ExUnit.AssertionError` fields (inspected with limits).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assertion {
    /// The assertion's message (`"Assertion with == failed"`).
    pub message: Option<String>,
    /// The asserted code.
    pub expr: Option<String>,
    /// Left value, inspected (≤ 8 KiB).
    pub left: Option<String>,
    /// Right value, inspected (≤ 8 KiB).
    pub right: Option<String>,
    /// Doctest source, for doctests.
    pub doctest: Option<String>,
    /// Comparison context (`:==`, `:===`, `{:match, …}`), inspected.
    pub context: Option<String>,
}

/// One stack frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Module (`Ledger.FailingTest`), or `None` for an anonymous function frame.
    pub module: Option<String>,
    /// Function name, or the inspected fun.
    pub function: Option<String>,
    /// Arity.
    pub arity: Option<u32>,
    /// Source file as the compiler recorded it (usually relative to the app).
    pub file: Option<String>,
    /// Line.
    pub line: Option<u32>,
    /// OTP application of the module (`ledger`, `ex_unit`, `elixir`), for user/dependency
    /// boundaries (W2).
    pub app: Option<String>,
}

impl Event {
    /// Decodes the payload of an EVENT frame with `method`.
    pub fn decode(method: u16, payload: &[u8]) -> Result<Event, DecodeError> {
        let t = etf::decode(payload)?;
        let t = &t;
        Ok(match method {
            method::VM_STARTED => Event::VmStarted(VmInfo {
                elixir: text(t, "elixir").unwrap_or_default(),
                otp: text(t, "otp").unwrap_or_default(),
                os_pid: text(t, "os_pid").unwrap_or_default(),
                at_us: at(t),
            }),
            method::SUITE_STARTED => Event::SuiteStarted(SuiteInfo {
                seed: uint(t, "seed").ok_or(DecodeError::Field("seed"))?,
                max_cases: uint(t, "max_cases").and_then(|v| u32::try_from(v).ok()),
                max_failures: text(t, "max_failures"),
                include: texts(t, "include"),
                exclude: texts(t, "exclude"),
                only_test_ids: uint(t, "only_test_ids"),
                trace: t.get("trace").and_then(Term::bool).unwrap_or(false),
                timeout: text(t, "timeout"),
                cwd: text(t, "cwd").map(PathBuf::from),
                app: text(t, "app"),
                test_location_relative_path: text(t, "test_location_relative_path"),
                at_us: at(t),
            }),
            method::SUITE_FINISHED => Event::SuiteFinished(SuiteTimes {
                run_us: uint(t, "run_us"),
                async_us: uint(t, "async_us"),
                load_us: uint(t, "load_us"),
                at_us: at(t),
            }),
            method::MODULE_STARTED => Event::ModuleStarted(ModuleInfo {
                module: text(t, "module").ok_or(DecodeError::Field("module"))?,
                file: text(t, "file").map(PathBuf::from),
                setup_all: t.get("setup_all").and_then(Term::bool).unwrap_or(false),
                test_count: uint(t, "test_count")
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(0),
                tests: t
                    .get("tests")
                    .and_then(Term::list)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|d| {
                        Some(DeclaredTest {
                            name: text(d, "name")?,
                            line: uint(d, "line").and_then(|v| u32::try_from(v).ok()),
                            describe: text(d, "describe"),
                        })
                    })
                    .collect(),
                truncated: !truncated(t).is_empty(),
                at_us: at(t),
            }),
            method::MODULE_FINISHED => Event::ModuleFinished(ModuleResult {
                module: text(t, "module").ok_or(DecodeError::Field("module"))?,
                file: text(t, "file").map(PathBuf::from),
                state: atom(t, "state").unwrap_or("ok").to_owned(),
                failures: failures(t),
                formatted: text(t, "formatted"),
                reason: text(t, "reason"),
                at_us: at(t),
            }),
            method::TEST_STARTED => Event::TestStarted(test_id(t)?),
            method::TEST_FINISHED => {
                let reason = text(t, "reason").unwrap_or_default();
                let state = match atom(t, "state") {
                    Some("passed") => TestState::Passed,
                    Some("failed") => TestState::Failed,
                    Some("skipped") => TestState::Skipped(reason),
                    Some("excluded") => TestState::Excluded(reason),
                    Some("invalid") => TestState::Invalid(reason),
                    Some(other) => TestState::Unknown(other.to_owned()),
                    None => return Err(DecodeError::Field("state")),
                };
                Event::TestFinished(Arc::new(TestResult {
                    id: test_id(t)?,
                    state,
                    time_us: uint(t, "time_us").unwrap_or(0),
                    tags: t
                        .get("tags")
                        .and_then(Term::list)
                        .unwrap_or(&[])
                        .iter()
                        .filter_map(|p| match p.tuple()? {
                            [k, v] => Some((k.text()?, v.text()?)),
                            _ => None,
                        })
                        .collect(),
                    logs: text(t, "logs").unwrap_or_default(),
                    failures: failures(t),
                    formatted: text(t, "formatted"),
                    truncated: truncated(t),
                }))
            }
            method::MAX_FAILURES_REACHED => Event::MaxFailuresReached,
            method::SIGQUIT => Event::Sigquit(
                t.get("running")
                    .and_then(Term::list)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(|r| test_id(r).ok())
                    .collect(),
            ),
            method::SUITE_ABORTED => Event::SuiteAborted(text(t, "reason").unwrap_or_default()),
            method::FORMATTER_ERROR => {
                Event::FormatterError(text(t, "message").unwrap_or_default())
            }
            other => Event::Unknown(other),
        })
    }

    /// The formatter's wall-clock timestamp (µs since the Unix epoch), for latency
    /// measurements; 0 if the event has none.
    pub fn at_us(&self) -> i64 {
        match self {
            Event::VmStarted(v) => v.at_us,
            Event::SuiteStarted(s) => s.at_us,
            Event::SuiteFinished(s) => s.at_us,
            Event::ModuleStarted(m) => m.at_us,
            Event::ModuleFinished(m) => m.at_us,
            Event::TestStarted(t) => t.at_us,
            Event::TestFinished(t) => t.id.at_us,
            _ => 0,
        }
    }
}

fn test_id(t: &Term<'_>) -> Result<TestId, DecodeError> {
    Ok(TestId {
        module: text(t, "module").ok_or(DecodeError::Field("module"))?,
        name: text(t, "name").ok_or(DecodeError::Field("name"))?,
        description: text(t, "description"),
        describe: text(t, "describe"),
        file: text(t, "file").map(PathBuf::from),
        line: uint(t, "line").and_then(|v| u32::try_from(v).ok()),
        test_type: atom(t, "test_type").map(str::to_owned),
        async_: t.get("async").and_then(Term::bool).unwrap_or(false),
        at_us: at(t),
    })
}

fn failures(t: &Term<'_>) -> Vec<Failure> {
    t.get("failures")
        .and_then(Term::list)
        .unwrap_or(&[])
        .iter()
        .map(|f| Failure {
            kind: text(f, "kind").unwrap_or_default(),
            exception: text(f, "exception"),
            message: text(f, "message"),
            assertion: f
                .get("assertion")
                .filter(|a| !a.is_nil())
                .map(|a| Assertion {
                    message: text(a, "message"),
                    expr: text(a, "expr"),
                    left: text(a, "left"),
                    right: text(a, "right"),
                    doctest: text(a, "doctest"),
                    context: text(a, "context"),
                }),
            stacktrace: f
                .get("stacktrace")
                .and_then(Term::list)
                .unwrap_or(&[])
                .iter()
                .map(|s| Frame {
                    module: text(s, "module"),
                    function: text(s, "function"),
                    arity: uint(s, "arity").and_then(|v| u32::try_from(v).ok()),
                    file: text(s, "file"),
                    line: uint(s, "line").and_then(|v| u32::try_from(v).ok()),
                    app: text(s, "app"),
                })
                .collect(),
        })
        .collect()
}

fn truncated(t: &Term<'_>) -> Vec<String> {
    t.get("truncated")
        .and_then(Term::list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|a| a.atom().map(str::to_owned))
        .collect()
}

fn text(t: &Term<'_>, key: &str) -> Option<String> {
    t.get(key).and_then(Term::text)
}

fn texts(t: &Term<'_>, key: &str) -> Vec<String> {
    t.get(key)
        .and_then(Term::list)
        .unwrap_or(&[])
        .iter()
        .filter_map(Term::text)
        .collect()
}

fn atom<'a>(t: &'a Term<'a>, key: &str) -> Option<&'a str> {
    t.get(key).and_then(Term::atom).filter(|a| *a != "nil")
}

fn uint(t: &Term<'_>, key: &str) -> Option<u64> {
    t.get(key)
        .and_then(Term::int)
        .and_then(|v| u64::try_from(v).ok())
}

fn at(t: &Term<'_>) -> i64 {
    t.get("at_us").and_then(Term::int).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(s: &str) -> Vec<u8> {
        let mut v = vec![119, s.len() as u8];
        v.extend_from_slice(s.as_bytes());
        v
    }

    fn bin(s: &[u8]) -> Vec<u8> {
        let mut v = vec![109];
        v.extend_from_slice(&(s.len() as u32).to_be_bytes());
        v.extend_from_slice(s);
        v
    }

    /// `term_to_binary(%{k => v, …})` with atom keys.
    fn map(pairs: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut v = vec![131, 116];
        v.extend_from_slice(&(pairs.len() as u32).to_be_bytes());
        for (k, val) in pairs {
            v.extend(atom(k));
            v.extend_from_slice(val);
        }
        v
    }

    /// IEX-15: what a newer formatter or ExUnit may send. A method this host does not know
    /// is `Unknown` (ignored), a new test state is `TestState::Unknown` (never a pass: ADR
    /// 1140), extra keys are ignored, non-UTF-8 text is decoded lossily, and a malformed
    /// payload is an error (counted as a lost event), never a panic.
    #[test]
    fn new_methods_states_and_keys_decode_without_loss_of_the_rest() {
        let e = Event::decode(200, &map(&[("anything", atom("new"))])).unwrap();
        assert_eq!(e, Event::Unknown(200));
        let finished = map(&[
            ("module", bin(b"ATest")),
            ("name", bin(b"test \xff odd")),
            ("state", atom("retried")),
            ("brand_new_key", bin(b"x")),
            ("time_us", vec![97, 7]),
        ]);
        let Event::TestFinished(r) = Event::decode(method::TEST_FINISHED, &finished).unwrap()
        else {
            panic!("not a finish");
        };
        assert_eq!(r.state, TestState::Unknown("retried".into()));
        assert_eq!(r.id.name, "test \u{fffd} odd");
        assert_eq!(r.time_us, 7);
        let no_state = map(&[("module", bin(b"ATest")), ("name", bin(b"test x"))]);
        assert!(Event::decode(method::TEST_FINISHED, &no_state).is_err());
        assert!(Event::decode(method::TEST_FINISHED, &[131, 116, 0, 0]).is_err());
    }
}
