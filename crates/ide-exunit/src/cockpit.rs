//! Failure cockpit data (ticket D-03, spec TE-03, W2, §8.7 "failure rendering"; ADR 0254).
//!
//! [`FailureView::build`] turns one test of a run into everything W2's panel shows, as plain
//! bounded data: the header (module, test, location, status, duration, seed, tags, run), per
//! failure the assertion with left/right values and a token-level diff, stack frames
//! classified as project, dependency or toolchain with resolved paths, ExUnit's formatted
//! text for shapes the panel does not recognize, captured logs, the console output written
//! while the test ran, and the "Copy reproduction" command. Every text is capped
//! ([`Limits`]) and says when it was cut (by the formatter's bounds or by these caps).

use std::path::{Path, PathBuf};

use ide_proc::{OutputView, Truncation};
use imara_diff::{Algorithm, Diff, InternedInput};

use crate::catalog::Catalog;
use crate::event::{Assertion, Frame};
use crate::model::{Status, TestRecord, TestRun};
use crate::rerun::{RERUN_CAVEAT, RerunCommand, push_quoted};

/// Caps for [`FailureView::build`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Tokens per side above which no diff is computed (values are still shown).
    pub diff_tokens: usize,
    /// Captured-log bytes kept (the end is kept: the failure is usually last).
    pub logs: usize,
    /// Console bytes kept from the test's span (the end is kept).
    pub console: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            diff_tokens: 4096,
            logs: 64 * 1024,
            console: 16 * 1024,
        }
    }
}

/// Text that may have been cut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bounded {
    /// The text kept.
    pub text: String,
    /// Bytes dropped before `text` (0 if complete as far as the host knows).
    pub dropped_bytes: u64,
    /// The formatter had already cut it at its own bound (the size is unknown).
    pub cut_at_source: bool,
}

impl Bounded {
    /// The marker line to show above `text`, if anything was cut.
    pub fn marker(&self) -> Option<String> {
        if self.dropped_bytes > 0 {
            Some(
                Truncation {
                    dropped_bytes: self.dropped_bytes,
                }
                .to_string(),
            )
        } else if self.cut_at_source {
            Some("[... earlier output cut by the test VM's bound ...]".to_owned())
        } else {
            None
        }
    }

    fn tail(bytes: &[u8], max: usize, cut_at_source: bool) -> Bounded {
        let skip = bytes.len().saturating_sub(max);
        // Start at a character boundary.
        let mut start = skip;
        while start < bytes.len() && (bytes[start] & 0xC0) == 0x80 {
            start += 1;
        }
        Bounded {
            text: String::from_utf8_lossy(&bytes[start..]).into_owned(),
            dropped_bytes: start as u64,
            cut_at_source,
        }
    }
}

/// Which side of the user/dependency boundary a frame is on (W2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameClass {
    /// The project's code (which application; the test module's frames included).
    Project(String),
    /// A dependency in `deps/`.
    Dependency(String),
    /// Elixir or OTP (`elixir`, `ex_unit`, `stdlib`, …).
    Toolchain(String),
    /// Not known.
    Unknown,
}

/// One stack frame for the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameView {
    /// `Mod.fun/arity`, or the frame's function text for anonymous functions.
    pub label: String,
    /// The frame as reported.
    pub frame: Frame,
    /// Which side it is on.
    pub class: FrameClass,
    /// The file on disk, if it exists (jump target with `frame.line`).
    pub path: Option<PathBuf>,
}

/// Where the cockpit finds files for frames.
#[derive(Clone, Debug, Default)]
pub struct FrameContext {
    /// `(app name, app directory)` of the project's applications.
    pub apps: Vec<(String, PathBuf)>,
    /// The project's `deps/` directory.
    pub deps_dir: Option<PathBuf>,
    /// The Elixir installation root (`…/lib/elixir/lib/enum.ex` lives below it), if known.
    pub elixir_root: Option<PathBuf>,
}

impl FrameContext {
    /// The context of a catalog's project (`deps/` at its root) and an optional Elixir root
    /// (the toolchain's `elixir` executable's grandparent directory).
    pub fn from_catalog(c: &Catalog, elixir_root: Option<PathBuf>) -> Self {
        Self {
            apps: c
                .apps()
                .iter()
                .map(|a| (a.name.clone(), a.dir.clone()))
                .collect(),
            deps_dir: Some(c.root().join("deps")),
            elixir_root,
        }
    }

    /// The Elixir root of a resolved toolchain (`<root>/bin/elixir`).
    pub fn elixir_root_of(toolchain: &ide_mix::Toolchain) -> Option<PathBuf> {
        let exe = &toolchain.elixir.as_ref()?.path;
        Some(exe.parent()?.parent()?.to_owned())
    }

    /// Classifies and resolves `f`; `app_dir` is the directory the test's suite ran in (for
    /// frames of test modules, which belong to no OTP application).
    pub fn frame(&self, f: &Frame, app_dir: &Path) -> FrameView {
        let label = match (&f.module, &f.function, f.arity) {
            (Some(m), Some(fun), Some(a)) => format!("{m}.{fun}/{a}"),
            (Some(m), Some(fun), None) => format!("{m}.{fun}"),
            (None, Some(fun), _) => fun.clone(),
            (Some(m), None, _) => m.clone(),
            (None, None, _) => "(unknown)".to_owned(),
        };
        let file = f.file.as_deref().map(Path::new);
        let project = |name: &str| self.apps.iter().find(|(n, _)| n == name);
        let (class, path) = match f.app.as_deref() {
            Some(app) if project(app).is_some() => {
                let dir = &project(app).unwrap().1;
                (
                    FrameClass::Project(app.to_owned()),
                    file.map(|p| dir.join(p)),
                )
            }
            Some(app) if TOOLCHAIN_APPS.contains(&app) => (
                FrameClass::Toolchain(app.to_owned()),
                match (&self.elixir_root, file) {
                    (Some(root), Some(p)) if ELIXIR_APPS.contains(&app) => {
                        Some(root.join("lib").join(app).join(p))
                    }
                    _ => None,
                },
            ),
            Some(app) => match &self.deps_dir {
                Some(deps) if deps.join(app).is_dir() => (
                    FrameClass::Dependency(app.to_owned()),
                    file.map(|p| deps.join(app).join(p)),
                ),
                _ => (FrameClass::Unknown, None),
            },
            None => match file {
                // Test modules (and scripts) have no OTP application: their files are
                // relative to the directory the suite ran in.
                Some(p) => {
                    let full = if p.is_absolute() {
                        p.to_owned()
                    } else {
                        app_dir.join(p)
                    };
                    let app = self
                        .apps
                        .iter()
                        .filter(|(_, d)| full.starts_with(d))
                        .max_by_key(|(_, d)| d.components().count())
                        .map(|(n, _)| n.clone());
                    match app {
                        Some(a) => (FrameClass::Project(a), Some(full)),
                        None => (FrameClass::Unknown, Some(full)),
                    }
                }
                None => (FrameClass::Unknown, None),
            },
        };
        let path = path.filter(|p| p.is_file());
        FrameView {
            label,
            frame: f.clone(),
            class,
            path,
        }
    }
}

/// Applications shipped with Elixir (sources under `<root>/lib/<app>/`).
const ELIXIR_APPS: &[&str] = &["elixir", "ex_unit", "mix", "logger", "eex", "iex"];

/// Elixir's and OTP's applications (not exhaustive for OTP; others classify as unknown
/// unless they are in `deps/`).
const TOOLCHAIN_APPS: &[&str] = &[
    "elixir",
    "ex_unit",
    "mix",
    "logger",
    "eex",
    "iex",
    "kernel",
    "stdlib",
    "erts",
    "compiler",
    "crypto",
    "ssl",
    "public_key",
    "inets",
    "asn1",
    "runtime_tools",
    "tools",
    "os_mon",
    "sasl",
    "mnesia",
    "xmerl",
    "syntax_tools",
    "parsetools",
];

/// How a span of a value relates to the other side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    /// The same on both sides.
    Equal,
    /// Only on this side (removed on the left, added on the right).
    Changed,
}

/// A byte range of a value with its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffSpan {
    /// Byte range in the value.
    pub start: u32,
    /// End (exclusive).
    pub end: u32,
    /// Equal or changed.
    pub kind: SpanKind,
}

/// Why a [`ValueDiff`] has no spans, or what limits it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffStatus {
    /// Spans cover both values completely.
    Complete,
    /// Spans are complete, but the test VM cut a value at its bound: the end differs from
    /// the real value.
    ValuesCut,
    /// More tokens than [`Limits::diff_tokens`] on a side: no diff, show the values.
    TooLarge,
    /// The assertion has no left and right value (e.g. `assert x`).
    NoValues,
}

/// Token-level diff of the inspected left and right values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueDiff {
    /// Spans over `left`, in order, covering it.
    pub left: Vec<DiffSpan>,
    /// Spans over `right`.
    pub right: Vec<DiffSpan>,
    /// Status.
    pub status: DiffStatus,
}

/// The assertion of one failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssertionView {
    /// The fields as the formatter sent them.
    pub assertion: Assertion,
    /// The diff of `left` and `right`.
    pub diff: ValueDiff,
}

/// One failure of the test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureDetail {
    /// `error`, `exit`, `throw`.
    pub kind: String,
    /// Exception module.
    pub exception: Option<String>,
    /// Message.
    pub message: Option<String>,
    /// Structured assertion, when the failure is an `ExUnit.AssertionError`.
    pub assertion: Option<AssertionView>,
    /// Frames, outermost last, as reported.
    pub frames: Vec<FrameView>,
    /// Index of the first project frame (the panel's default jump target).
    pub first_project_frame: Option<usize>,
}

/// Everything W2 shows for one test result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureView {
    /// Module.
    pub module: String,
    /// ExUnit name.
    pub name: String,
    /// Enclosing describe.
    pub describe: Option<String>,
    /// Test file relative to the suite's directory, `/` separators.
    pub file: Option<String>,
    /// Absolute test file.
    pub path: Option<PathBuf>,
    /// Line of the test.
    pub line: Option<u32>,
    /// Status in this run.
    pub status: Status,
    /// Duration, µs.
    pub time_us: u64,
    /// The suite's seed.
    pub seed: Option<u64>,
    /// Tags as the run reported them `(key, inspected value)`.
    pub tags: Vec<(String, String)>,
    /// The run's identity.
    pub run_id: u64,
    /// The failures (empty for a non-failing result).
    pub failures: Vec<FailureDetail>,
    /// ExUnit's formatted failure: show it when no failure has an assertion, or on request.
    pub formatted: Option<String>,
    /// Captured logs (`capture_log: true`).
    pub logs: Bounded,
    /// Console output received while the test ran (approximate: see
    /// [`crate::ConsoleSpan`]); `None` if the run's console does not cover it.
    pub console: Option<Bounded>,
    /// True if no other test ran while this one did (the console text is its own).
    pub console_exclusive: bool,
    /// Fields the test VM cut to its bounds.
    pub truncated: Vec<String>,
    /// **Rerun test (same seed)**.
    pub rerun_test: Option<RerunCommand>,
    /// **Rerun original selection (same seed)**.
    pub rerun_selection: Option<RerunCommand>,
    /// What to show next to both rerun actions.
    pub rerun_caveat: &'static str,
    /// "Copy reproduction": a shell line that reruns the test with its seed from anywhere.
    pub reproduction: Option<String>,
}

impl FailureView {
    /// Builds the view of `record` (a test of `model`). `console` is the run's console
    /// ([`crate::Run::console`]`(0)`), if still available; `ctx` resolves frames.
    pub fn build(
        model: &TestRun,
        record: &TestRecord,
        console: Option<OutputView<'_>>,
        ctx: &FrameContext,
        limits: &Limits,
    ) -> FailureView {
        let suite = model.suites.get(record.suite);
        let app_dir = suite.map_or(model.request.cwd.as_path(), |s| s.app_dir.as_path());
        let result = record.result.as_deref();
        let truncated = result.map(|r| r.truncated.clone()).unwrap_or_default();
        let failures = result
            .map(|r| {
                r.failures
                    .iter()
                    .map(|f| {
                        let frames: Vec<FrameView> = f
                            .stacktrace
                            .iter()
                            .map(|fr| ctx.frame(fr, app_dir))
                            .collect();
                        let first_project_frame = frames
                            .iter()
                            .position(|v| matches!(v.class, FrameClass::Project(_)));
                        FailureDetail {
                            kind: f.kind.clone(),
                            exception: f.exception.clone(),
                            message: f.message.clone(),
                            assertion: f.assertion.as_ref().map(|a| AssertionView {
                                diff: value_diff(a, &truncated, limits.diff_tokens),
                                assertion: a.clone(),
                            }),
                            frames,
                            first_project_frame,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let logs = result.map_or_else(Bounded::default, |r| {
            Bounded::tail(
                r.logs.as_bytes(),
                limits.logs,
                truncated.iter().any(|t| t == "logs"),
            )
        });
        let (console, console_exclusive) = match (record.console, console) {
            (Some(span), Some(view)) => {
                let end = span.end.unwrap_or(view.end_offset).min(view.end_offset);
                let first = view.end_offset - view.len() as u64;
                let lost = first.saturating_sub(span.start);
                let from = span.start.max(first);
                let mut bytes = Vec::with_capacity((end.saturating_sub(from)) as usize);
                let skip = (from - first) as usize;
                let take = end.saturating_sub(from) as usize;
                bytes.extend(
                    view.head
                        .iter()
                        .chain(view.tail.iter())
                        .skip(skip)
                        .take(take),
                );
                let mut b = Bounded::tail(&bytes, limits.console, false);
                b.dropped_bytes += lost;
                (Some(b), span.alone)
            }
            _ => (None, false),
        };
        let rerun_test = model.rerun_test(&record.key);
        let reproduction = rerun_test.as_ref().map(reproduction);
        FailureView {
            module: record.key.module.clone(),
            name: record.key.name.clone(),
            describe: record.describe.clone(),
            file: model.relative_file(record),
            path: record.key.file.clone(),
            line: record.key.line,
            status: record.status.clone(),
            time_us: result.map_or(0, |r| r.time_us),
            seed: model.seed(record.suite),
            tags: result.map(|r| r.tags.clone()).unwrap_or_default(),
            run_id: model.run_id,
            failures,
            formatted: result.and_then(|r| r.formatted.clone()),
            logs,
            console,
            console_exclusive,
            truncated,
            rerun_selection: model.rerun_selection(),
            rerun_test,
            rerun_caveat: RERUN_CAVEAT,
            reproduction,
        }
    }
}

/// `cd <dir> && MIX_ENV=test mix test …` (POSIX shells), or the PowerShell equivalent on
/// Windows: the command reruns the test with its seed from any directory.
pub fn reproduction(cmd: &RerunCommand) -> String {
    let mut s = String::new();
    let dir = cmd.request.cwd.to_string_lossy();
    if cfg!(windows) {
        s.push_str("cd ");
        push_quoted(&mut s, &dir);
        s.push_str("; $env:MIX_ENV='test'; ");
    } else {
        s.push_str("cd ");
        push_quoted(&mut s, &dir);
        s.push_str(" && MIX_ENV=test ");
    }
    s.push_str(&cmd.display());
    s
}

/// Tokens of an inspected value: identifier/number runs, whitespace runs, and single other
/// characters (punctuation, quotes), as byte ranges.
fn tokenize(s: &str, max: usize, out: &mut Vec<(u32, u32)>) -> bool {
    out.clear();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if out.len() >= max {
            return false;
        }
        let c = b[i];
        let class = |x: u8| {
            if x.is_ascii_alphanumeric() || x == b'_' || x >= 0x80 {
                1
            } else if x.is_ascii_whitespace() {
                2
            } else {
                0
            }
        };
        let k = class(c);
        let mut j = i + 1;
        if k != 0 {
            while j < b.len() && class(b[j]) == k {
                j += 1;
            }
        }
        out.push((i as u32, j as u32));
        i = j;
    }
    true
}

/// The bounded token diff of an assertion's left and right values.
pub fn value_diff(a: &Assertion, truncated: &[String], max_tokens: usize) -> ValueDiff {
    let (Some(left), Some(right)) = (a.left.as_deref(), a.right.as_deref()) else {
        return ValueDiff {
            left: Vec::new(),
            right: Vec::new(),
            status: DiffStatus::NoValues,
        };
    };
    let mut lt = Vec::new();
    let mut rt = Vec::new();
    if !tokenize(left, max_tokens, &mut lt) || !tokenize(right, max_tokens, &mut rt) {
        return ValueDiff {
            left: Vec::new(),
            right: Vec::new(),
            status: DiffStatus::TooLarge,
        };
    }
    let mut input: InternedInput<&str> = InternedInput::default();
    input.update_before(lt.iter().map(|&(s, e)| &left[s as usize..e as usize]));
    input.update_after(rt.iter().map(|&(s, e)| &right[s as usize..e as usize]));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_no_heuristic(&input);
    let spans = |toks: &[(u32, u32)], changed: &dyn Fn(u32) -> bool| {
        let mut v: Vec<DiffSpan> = Vec::new();
        for (i, &(s, e)) in toks.iter().enumerate() {
            let kind = if changed(i as u32) {
                SpanKind::Changed
            } else {
                SpanKind::Equal
            };
            match v.last_mut() {
                Some(last) if last.kind == kind && last.end == s => last.end = e,
                _ => v.push(DiffSpan {
                    start: s,
                    end: e,
                    kind,
                }),
            }
        }
        v
    };
    let l = spans(&lt, &|i| diff.is_removed(i));
    let r = spans(&rt, &|i| diff.is_added(i));
    let cut = truncated.iter().any(|t| t == "left" || t == "right");
    ValueDiff {
        left: l,
        right: r,
        status: if cut {
            DiffStatus::ValuesCut
        } else {
            DiffStatus::Complete
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assertion(l: &str, r: &str) -> Assertion {
        Assertion {
            message: Some("Assertion with == failed".into()),
            expr: Some("a == b".into()),
            left: Some(l.into()),
            right: Some(r.into()),
            doctest: None,
            context: Some("==".into()),
        }
    }

    fn changed(v: &str, spans: &[DiffSpan]) -> Vec<String> {
        spans
            .iter()
            .filter(|s| s.kind == SpanKind::Changed)
            .map(|s| v[s.start as usize..s.end as usize].to_owned())
            .collect()
    }

    #[test]
    fn struct_diff_marks_the_changed_field() {
        let l = "%Ledger.Entry{kind: :deposit, amount: 5, memo: \"rent\"}";
        let r = "%Ledger.Entry{kind: :deposit, amount: 5, memo: \"food\"}";
        let d = value_diff(&assertion(l, r), &[], 4096);
        assert_eq!(d.status, DiffStatus::Complete);
        assert_eq!(changed(l, &d.left), vec!["rent"]);
        assert_eq!(changed(r, &d.right), vec!["food"]);
        // Spans cover the values exactly.
        assert_eq!(d.left.first().unwrap().start, 0);
        assert_eq!(d.left.last().unwrap().end as usize, l.len());
    }

    #[test]
    fn bounds() {
        let big = "1, ".repeat(3000);
        let d = value_diff(&assertion(&big, "2"), &[], 4096);
        assert_eq!(d.status, DiffStatus::TooLarge);
        let d = value_diff(&assertion("1", "2"), &["left".into()], 4096);
        assert_eq!(d.status, DiffStatus::ValuesCut);
        let mut a = assertion("1", "2");
        a.left = None;
        assert_eq!(value_diff(&a, &[], 4096).status, DiffStatus::NoValues);
        let b = Bounded::tail("é".repeat(100).as_bytes(), 11, false);
        assert!(b.text.chars().all(|c| c == 'é'));
        assert_eq!(b.dropped_bytes as usize + b.text.len(), 200);
        assert!(
            b.marker()
                .unwrap()
                .contains("bytes of earlier output truncated")
        );
    }

    #[test]
    fn frames_are_classified() {
        let dir = std::env::temp_dir().join(format!("iridis-frames-{}", std::process::id()));
        let app = dir.join("apps/ledger");
        std::fs::create_dir_all(app.join("lib")).unwrap();
        std::fs::create_dir_all(app.join("test")).unwrap();
        std::fs::create_dir_all(dir.join("deps/jason/lib")).unwrap();
        std::fs::write(app.join("lib/ledger.ex"), "").unwrap();
        std::fs::write(app.join("test/ledger_test.exs"), "").unwrap();
        std::fs::write(dir.join("deps/jason/lib/jason.ex"), "").unwrap();
        let ctx = FrameContext {
            apps: vec![("ledger".into(), app.clone())],
            deps_dir: Some(dir.join("deps")),
            elixir_root: None,
        };
        let f = |module: &str, file: &str, app: Option<&str>| Frame {
            module: Some(module.into()),
            function: Some("f".into()),
            arity: Some(1),
            file: Some(file.into()),
            line: Some(3),
            app: app.map(str::to_owned),
        };
        let v = ctx.frame(&f("Ledger", "lib/ledger.ex", Some("ledger")), &app);
        assert_eq!(v.class, FrameClass::Project("ledger".into()));
        assert_eq!(v.path, Some(app.join("lib/ledger.ex")));
        assert_eq!(v.label, "Ledger.f/1");
        let v = ctx.frame(&f("Jason", "lib/jason.ex", Some("jason")), &app);
        assert_eq!(v.class, FrameClass::Dependency("jason".into()));
        assert!(v.path.is_some());
        let v = ctx.frame(&f("Enum", "lib/enum.ex", Some("elixir")), &app);
        assert_eq!(v.class, FrameClass::Toolchain("elixir".into()));
        let v = ctx.frame(&f("LedgerTest", "test/ledger_test.exs", None), &app);
        assert_eq!(v.class, FrameClass::Project("ledger".into()));
        assert!(v.path.is_some());
        let v = ctx.frame(&f("Other", "lib/x.ex", Some("other")), &app);
        assert_eq!(v.class, FrameClass::Unknown);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
