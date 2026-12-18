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

## Pieces

| | |
|---|---|
| `formatter/` (repo root) | The Elixir side: `Iridis.ExUnitFormatter` (GenServer), a boot hook and the channel process. Embedded in this crate; compiled per toolchain on first use. |
| `ExUnitRunner` | Starts runs; owns the `Supervisor` and the `FormatterCache`. One per IDE. |
| `Run` | One `mix test`: `next_event`, `model`, `cancel`/`canceller`. |
| `TestRun` | The model: suites (seed, app dir), tests keyed by module + name + file + line, outcome. |
| `RerunCommand` | `rerun_test`, `rerun_selection`, `rerun_failed`: cwd + args, `display()`. |
| `event` | Wire schema (protocol 1, version 1, Erlang terms) and decoding. |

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

## Tests

```sh
cargo test -p ide-exunit                 # unit tests (decoder, schema, model, reruns, detection)
. ~/.local/iridis-toolchains/env.sh      # one cell's elixir/erl first on PATH
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-exunit --test elixir -- --ignored --nocapture --test-threads=1
IRIDIS_ELIXIR_TESTS=1 IRIDIS_EXUNIT_PERF=1 cargo test --release -p ide-exunit --test elixir perf -- --ignored --nocapture
```

The integration tests run the library and umbrella fixtures (copied to a temp dir; the
project's files must be byte-identical afterwards), cancel a run, drop the host mid-run,
and check compile failures. In CI, `IRIDIS_CELL=elixir-1.20/otp-29` additionally pins the
expected versions. With several local toolchains, give each cell its own `MIX_HOME` (a Hex
archive built for a newer OTP does not load on OTP 27).
