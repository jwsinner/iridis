# ide-exunit

Structured ExUnit results for Iridis (spec §8.7, TE-01–TE-04, W2; ticket A-11): runs
`mix test` with the IDE's formatter next to the project's own, streams suite/module/test
events over the framed channel into a test-run model, cancels runs, and builds the exact
rerun commands. UI-independent and synchronous (threads, no async runtime). Decisions:
ADRs [0090](../../docs/adr/0090-exunit-payload-encoding-etf.md) (ETF payloads),
[0091](../../docs/adr/0091-exunit-event-schema-and-outcomes.md) (schema, outcomes),
[0092](../../docs/adr/0092-exunit-formatter-build-and-loading.md) (build and loading),
[0093](../../docs/adr/0093-exunit-project-formatters.md) (project formatters),
[0094](../../docs/adr/0094-exunit-rerun-commands.md) (reruns). Measurements:
[docs/perf/a-11-exunit.md](../../docs/perf/a-11-exunit.md).

Phase D (tickets D-01–D-04, the W2 cockpit core) adds the test catalog, run targets,
queued test jobs, failure cockpit data and stale runs on save: ADRs
[0250](../../docs/adr/0250-phase-d-ticket-refinement.md)–[0256](../../docs/adr/0256-s2f-test-budget-proposal.md),
measurements [docs/perf/d-exunit.md](../../docs/perf/d-exunit.md).

## Pieces

| | |
|---|---|
| `formatter/` (repo root) | The Elixir side: `Iridis.ExUnitFormatter` (GenServer), a boot hook and the channel process. Embedded in this crate; compiled per toolchain on first use. |
| `ExUnitRunner` | Starts runs; owns the `Supervisor` and the `FormatterCache`. One per IDE. |
| `Run` | One `mix test`: `next_event`, `model`, `cancel`/`canceller`. |
| `TestRun` | The model: suites (seed, app dir), tests keyed by module + name + file + line, outcome. |
| `RerunCommand` | `rerun_test`, `rerun_selection`, `rerun_failed`: cwd + args, `display()`. |
| `event` | Wire schema (protocol 1, version 1, Erlang terms) and decoding. |
| `Discoverer` | Static discovery of one test file (cold scanner): modules, describes, tests, doctests, generated (interpolated) placeholders, tags with ExUnit precedence. Text only: fine untrusted. |
| `Catalog` | The test tree across runs (D-01): stable node identities (app, kind, module, name), static + runtime reconciliation, last result per node, live state, `tree()` rows, `at_line()` for the gutter, `failures()`. |
| `Target`, `Catalog::command` | Run targets (D-02) → exact `RunRequest` + display text + optional note. |
| `TestJob` | One test run through the C-05 `JobQueue` (reserve, start on grant, attach, finish); cancel while queued spawns nothing. |
| `FailureView` | Cockpit data for one result (D-03): assertion with token diff, classified frames with paths, bounded logs and console, reruns, reproduction line. |
| `StaleScheduler`, `StaleRunner` | Stale tests on save (D-04): opt-in policy with an injected clock, and its driver over `TestJob`. A follow-up waits `MTIME_SETTLE` (1.1 s) after the previous stale run, and saves during or just after a run are re-stamped through `RunOptions::restamp` before `mix test` (Mix compares whole-second mtimes; ADR 0630). If you drive `StaleScheduler` yourself, pass `take_restamp()` into the run's `RunOptions`. |

## Starting a run and receiving results

```rust,no_run
use std::time::Duration;
use ide_exunit::{ExUnitRunner, FormatterCache, Outcome, RunEvent, RunOptions, RunRequest, Status};
use ide_mix::toolchain::{Request, resolve};
use ide_proc::Supervisor;

let sup = Supervisor::new();                                  // the IDE's one supervisor
let cache = FormatterCache::new(ide_exunit::default_cache_dir().expect("cache dir"));
let runner = ExUnitRunner::new(sup.clone(), cache);

let project = std::path::Path::new("/path/to/project");
let store = ide_mix::TrustStore::open_default()?;            // the IDE keeps one
let trusted = store.get(project).expect("tests run in trusted projects only");
let toolchain = resolve(&sup, &Request::trusted(&trusted));
// Optional, in the background when the toolchain resolves: compiles the formatter
// (~0.4 s, once per Elixir minor × OTP major) so the first run starts at once.
runner.prepare(&toolchain)?;

// `mix test test/accounts_test.exs:42` in the app directory (umbrella: the app's dir).
// `start` returns `StartError::Untrusted` unless the toolchain was resolved with a token
// covering that directory (ADR 0191), and spawns through the token, so revoking trust lists
// and stops the run. `prepare` refuses an untrusted toolchain the same way.
let request = RunRequest::new(project, ["test/accounts_test.exs:42"]);
let mut run = runner.start(&toolchain, request, &RunOptions::default())?;
let cancel = run.canceller();                 // Send + Clone: give it to the Stop button

loop {
    // Call from a background thread (or poll with a short timeout from the UI loop).
    match run.next_event(Duration::from_millis(16)) {
        Some(RunEvent::Output { stream, bytes }) => { /* console pane: raw ExUnit output */ let _ = (stream, bytes); }
        Some(RunEvent::Test { event, .. }) => {
            // Already folded into run.model(); update the test tree incrementally from it.
            let _ = event;
        }
        Some(RunEvent::Lost(n)) => eprintln!("{n} events lost"),
        Some(RunEvent::Finished(outcome)) => {
            let m = run.model();
            println!("{outcome:?} {:?} seed {:?}", m.counts(), m.seed(0));
            break;
        }
        None => {} // timeout: nothing new
    }
}
# let _ = cancel;
# Ok::<(), Box<dyn std::error::Error>>(())
```

`Run::wait()` / `wait_with(|event| …)` run to the end on the calling thread. Dropping an
unfinished `Run` cancels it.

**Outcome** (`TestRun::outcome`): `Passed` only if every suite finished, nothing failed or
was invalid, the exit status was 0 and the user did not cancel. `Cancelled` (never a pass),
`Failed`, `StartupFailed` (compile error, `test_helper.exs` failure, a test file that does
not compile; `model.connected` says whether the VM came up), `Interrupted` (VM died
mid-suite), `NoEvents` (exit 0 but no suite: unknown, not a pass).

**Per test** (`TestRecord`): `key` (module, name, absolute file, line), `suite` (index into
`model.suites`, which carry the seed and `app_dir`), `describe`, `status` (`Pending`,
`Running`, `Passed`, `Failed`, `Skipped(reason)`, `Excluded(reason)`, `Invalid(reason)`,
`Interrupted`, `NotRun`), and `result` once finished: `time_us`, `tags`, `logs` (captured
logs), `failures` (kind, exception, message, `assertion` with bounded `expr`/`left`/`right`,
`stacktrace` frames with `app` for user/dependency boundaries) and `formatted` (ExUnit's
canonical failure text, for shapes the UI does not recognize). Fields cut by the formatter's
bounds are listed in `result.truncated`. `model.module_failures` holds `setup_all` failures.

## Cancelling

```rust,ignore
cancel.cancel();   // any thread; graceful stop, then forced after RunOptions::cancel_grace (2 s)
```

The run then ends with `RunEvent::Finished(Outcome::Cancelled)`; finished tests keep their
results, the running one becomes `Interrupted`, the rest `NotRun`. Stopping goes through
`ide_proc` (whole tree; no owned process left). OTP 27/28 VMs take ~1 s to exit on SIGTERM
(also without the formatter); OTP 29 ~60 ms.

## Debugging a run (DBG-08)

```rust,ignore
let listener = ide_runtime::helper::RuntimeListener::bind()?;
let opts = RunOptions {
    debug: Some(ide_exunit::DebugRun {
        helper: helper_dist.clone(),                    // HelperDist::install(...)
        channel_env: listener.env_vars().to_vec(),
    }),
    ..RunOptions::default()
};
let run = runner.start(&toolchain, request, &opts)?;   // `+D`, the helper, `--trace`
let mut rs = listener.accept(timeout)?;                  // off the UI thread
debug_session.bind_test_run_session(&mut rs)?;           // breakpoints by name, TEST_READY
```

The caller checks OTP 29+ first. The formatter's `init` holds the run until the session's
breakpoints are armed and the run's test files compiled (ADRs 0610-0612). Stop: detach the
session, then cancel.

## Rerun commands (TE-04)

```rust,ignore
let model = run.model();
let failed = model.failed().next().unwrap();
let one  = model.rerun_test(&failed.key).unwrap();   // Rerun test (same seed)
let all  = model.rerun_selection().unwrap();          // Rerun original selection (same seed)
let bad  = model.rerun_failed().unwrap();             // Rerun all failed
println!("{}", one.display());   // mix test test/ledger/failing_test.exs:34 --seed 88286
// Run it: the same API, from the command's directory (the test's app in an umbrella).
let rerun = runner.start(&toolchain, one.request.clone(), &RunOptions::default())?;
// Show ide_exunit::RERUN_CAVEAT next to both actions; show `one.note` if set.
```

`display()` is the "Copy reproduction" text (the IDE always adds `MIX_ENV=test`). Rules:
ADR 0094.

## Phase D API in one place

```rust,ignore
// Open: one catalog per project; discovery is text-only (fine before trust).
let mut catalog = Catalog::from_project(&project_model);
let mut disc = Discoverer::new();
catalog.discover_all(&mut disc);
// On save or buffer change of a test file: cheap, skipped if the content is unchanged.
catalog.discover_file(&mut disc, &path, &bytes);

// Render: rows in display order; `structure_version()` / `results_version()` say when.
let mut rows = Vec::new();
catalog.tree(&mut rows);                // Row::App / File / Node(id, depth) / Unmapped
let here = catalog.at_line(file, line); // gutter: nodes declared on this line

// Run a target through the queue (needs the TrustedProject token).
let cmd = catalog.command(Target::Node(id))?;       // or Suite, App, File, Line, FailedOnly
stale.user_run_requested();                         // a user run cancels an active stale run
let seq = catalog.begin_run(job_id.0, &cmd.request, RunReason::User);
let mut job = TestJob::start(&queue, &runner, &token, &toolchain, catalog.root(),
                             cmd.request.clone(), RunOptions::default(), JobOptions::default())?;
while let Some(ev) = job.next_event(timeout) {
    match ev {
        TestJobEvent::Run(RunEvent::Test { event, .. }) => {
            catalog.apply(seq, job.model().unwrap(), &event);
        }
        TestJobEvent::Finished(_) => { catalog.finish_run(seq, job.model().unwrap()); break }
        _ => {}
    }
}

// Cockpit for a selected result of that run.
let ctx = FrameContext::from_catalog(&catalog, FrameContext::elixir_root_of(&toolchain));
let view = FailureView::build(job.model().unwrap(), record,
                              job.run().map(|r| r.console(0)), &ctx, &Limits::default());

// Stale runs: StaleRunner::new(root, settings); note_save on every save; tick at
// next_deadline() (and when a user run ends) with user_busy; drive next_event like a job.
```

## GUI checklist (ide-ui, in order)

All nine are done in `crates/ide-ui/src/exunit_ui/` (ADRs 0270–0275; measurements in
`docs/perf/d-gui.md`). The gutter has no tooltip (the editor's gutter API has none): its
command shows in the RUN dock when the run starts.

1. **Catalog on open.** Build `Catalog::from_project` from the project model (provisional
   model first, re-create on the probed one), `discover_all` off the UI thread; call
   `discover_file` from the document store on save and on buffer edits of test files
   (debounced like highlighting). Keep one `Discoverer` per worker.
2. **Tests navigator.** Render `Catalog::tree` rows (virtualized); icon by `NodeKind`,
   status by `Node::result` (`ResultStatus`) and `Node::live` (pending/running spinner),
   dim `Origin::Static` nodes that never ran, mark `missing_at_runtime`, "outdated" via
   `result_outdated`, "stale run" badge when `RunInfo::reason == RunReason::Stale`. Redraw
   when `structure_version()` or `results_version()` changes.
3. **Gutter.** `Catalog::at_line(file, line)` for run buttons and pass/fail markers on test,
   describe and module lines of open test files.
4. **Run actions.** Gutter, tree context menu and palette commands map to `Target`s
   (`Suite`, `App`, `File`, `Line` for "run test at cursor", `Node`, `FailedOnly`); show
   `TargetCommand::display()` in the tooltip and `note` when set; errors (`TargetError`) as a
   disabled item with the reason.
5. **Queued runs.** Start every user run with `TestJob::start` (call
   `StaleRunner::user_run_requested` first); drive `next_event` on a worker; show
   `TestJob::state()` (queued position / "waiting for Mix") from the queue; cancel button →
   `canceller().cancel()`; `Outcome::Cancelled` is never shown as a pass. Fold events with
   `Catalog::begin_run` / `apply` / `finish_run`.
6. **Failure cockpit (W2).** On selection, `FailureView::build` with the job's model and
   `run().console(0)`; left/right with `ValueDiff` spans highlighted (`SpanKind::Changed`),
   `DiffStatus` notes, frames grouped by `FrameClass` (project prominent, deps/toolchain
   dimmed, `first_project_frame` as default jump, `path` + `frame.line` as targets),
   `Bounded::marker()` above cut logs/console, `console_exclusive` false → "output may
   include other tests", buttons Rerun test / Rerun selection with `rerun_caveat`,
   "Copy reproduction" → `reproduction`.
7. **Rerun all failed.** `Target::FailedOnly` (the catalog's failures across runs), or
   `TestRun::rerun_failed` for one run's failures.
8. **Stale setting.** A persisted setting (off by default) → `StaleRunner::set_settings`;
   call `note_save` for every saved file; schedule `tick` at `next_deadline()` and after
   each user run ends (`user_busy` = a user `TestJob` is queued or running); status item
   while the stale job is waiting/deferred/running; never call it without a token (it
   refuses anyway).
9. **Perf.** Mark `Phase::TestResultShown` when the selected/stale result is rendered; add
   the perf-e2e scenario for `s2f.test.ide` (ADR 0256) and check the 250 ms
   event → rendered budget (§8.8.2) on the 5,000-test generated suite.

## Tests

```sh
cargo test -p ide-exunit                 # unit tests (decoder, schema, model, reruns, detection)
. ~/.local/iridis-toolchains/env.sh      # one cell's elixir/erl first on PATH
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-exunit --test elixir -- --ignored --nocapture --test-threads=1
IRIDIS_ELIXIR_TESTS=1 IRIDIS_EXUNIT_PERF=1 cargo test --release -p ide-exunit --test elixir perf -- --ignored --nocapture
# Phase D: catalog vs real runs, targets vs real Mix, queue, cockpit, --stale
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-exunit --test phase_d -- --ignored --nocapture --test-threads=1
IRIDIS_ELIXIR_TESTS=1 IRIDIS_EXUNIT_PERF=1 cargo test --release -p ide-exunit --test phase_d perf_ -- --ignored --nocapture --test-threads=1
cargo xtask bench instr --package ide-exunit   # instruction counts (benches/instr_exunit.rs)
```

Without Elixir: `tests/catalog.rs` (discovery of the fixtures, reconciliation and target
commands from built events), `tests/allocs.rs` (0 allocations per known test's events),
`tests/trust.rs` (nothing runs untrusted, including queued and stale jobs).

The integration tests run the library and umbrella fixtures (copied to a temp dir; the
project's files must be byte-identical afterwards), cancel a run, drop the host mid-run,
and check compile failures. In CI, `IRIDIS_CELL=elixir-1.20/otp-29` additionally pins the
expected versions. With several local toolchains, give each cell its own `MIX_HOME` (a Hex
archive built for a newer OTP does not load on OTP 27).
