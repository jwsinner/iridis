# 0091 — ExUnit event schema, versioning and run outcomes

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11, under spec §13.0 (lead agent reviews) · **Tickets:** A-11 (consumed by D-01–D-03)

## Context
Spec §8.7 asks for suite/module/test events including the seed, the states passed, failed,
excluded/skipped, invalid, not run, interrupted, compile/startup failure and unknown;
TE-03/W2 need structured assertions, frames, captured output, duration, tags; bounded
rendering and no unbounded application `Inspect`. Spec §9.1 budgets ExUnit event →
rendered result at p95 ≤ 250 ms. ExUnit's formatter protocol (1.19, 1.20) casts
`{:suite_started, opts}`, `{:module_started, %TestModule{}}`, `{:test_started, %Test{}}`,
`{:test_finished, %Test{}}`, `{:module_finished, …}`, `{:suite_finished, times}`,
`:max_failures_reached`, `{:sigquit, …}` to every formatter.

## Research
- ExUnit sources v1.19.7 and v1.20.5 (`event_manager.ex`, `runner.ex`, `ex_unit.ex`,
  `formatter.ex`, `mix/tasks/test.ex`, `mix/compilers/test.ex`): the events above are the
  same in both; `%ExUnit.Test{}` gained `:description` in 1.20; `%TestModule{}` has
  `:file`, `:setup_all?`, `:parameters` since 1.18.
- `Mix.Compilers.Test.require_and_run/4` starts the suite (`ExUnit.async_run/0`) **before**
  requiring test files; a test file that fails to compile makes Mix call `Task.shutdown` on
  the runner and exit 1: the suite starts and never finishes, and formatters are killed
  without `terminate/2`. Verified on all four cells (test `compile_errors_are_startup_failures`).
- An umbrella run from the root runs one suite per app in one VM; ExUnit persists the
  generated seed, so all apps share it (verified).
- Event rates: 1,000 trivial tests finish in ~70 ms, i.e. bursts of ~30 events/ms.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **One EVENT method per ExUnit event; payload a map with atom keys; additive fields within a version; bounded, inspected values** | Small payloads (~350 B passed), one decode per event | Lenient decoding: unknown keys ignored, missing optional keys `None`; easy to extend | Everything W2 shows is in the event | Map keys repeated per event (~100 B) |
| Positional tuples (`{:test_finished, mod, name, …}`) | ~30% smaller | Every addition is a version bump | — | Fragile |
| Forward raw ExUnit structs (`term_to_binary(test)`) | No shaping cost | Host must understand ExUnit internals per version | — | Unbounded user terms (left/right, tags, exceptions) cross the wire; pids, refs, funs |

Versioning: protocol ID 1 (the helper uses 2), protocol version 1 in HELLO, checked by the
host (`ChannelConfig::protocol_versions`). Adding a key or a method is not a version bump
(old hosts ignore them; unknown methods decode to `Event::Unknown`); changing a key's
meaning or type is.

## Decision
Methods (ExUnit protocol v1): 1 `vm_started` (sent by the boot hook on connect, before Mix
compiles), 2 `suite_started` (seed, max_cases, max_failures, include/exclude as `key:value`
strings, only_test_ids count, trace, timeout, cwd = app directory, Mix app,
test_location_relative_path), 3 `suite_finished` (run/async/load µs), 4 `module_started`
(module, file, setup_all, the module's tests: name, line, describe; ≤ 2,000),
5 `module_finished` (state ok/failed/skipped; `setup_all` failures and formatted text),
6 `test_started`, 7 `test_finished` (identity: module, name, description, describe, file,
line, test_type, async; state passed/failed/skipped/excluded/invalid with reason; time_us;
user tags ≤ 32, values inspected ≤ 256 B; captured logs, last 64 KiB; failures ≤ 8, each
kind, exception module, message ≤ 8 KiB, assertion {message, expr, left, right, doctest,
context} each ≤ 8 KiB, stacktrace ≤ 32 frames {module, function, arity, file, line, app};
`formatted` = `ExUnit.Formatter.format_test_failure/5` plain text ≤ 16 KiB),
8 `max_failures_reached`, 9 `sigquit`, 10 `formatter_error`, 11 `suite_aborted` (the
suite's formatter died before `suite_finished`; reason `:shutdown` = Mix stopped the run
because a test file failed to load). Every payload has `at_us` (formatter wall clock) for
latency measurement and `truncated: [field, …]` plus the frame's TRUNCATED flag when a bound
was applied. Terms are inspected with `limit: 50, printable_limit: 4096`; failures to
inspect produce a placeholder, never a crash.

Run outcome (host, `TestRun::finish`): **Passed** only if not cancelled, ≥ 1 suite, every
suite finished, no failed or invalid test and exit status 0; **Cancelled** whenever the user
cancelled (never a pass, TE-02); **StartupFailed** when no suite started and the exit was
non-zero, or a suite was aborted with `:shutdown` and the exit was non-zero; **Interrupted**
when a suite started but did not finish otherwise; **NoEvents** when `mix test` exited 0
without a suite (formatter not loaded, or no test files): unknown, not a pass. Tests running
at the end become *interrupted*; tests announced by `module_started` but never started
become *not run*.

## Reasoning
Performance: payloads stay small and bounded, so the per-event cost is a few µs in the VM
and < 1 µs on the host; measured p95 event → host latency is 3.1 ms on 1,000 tests
(`docs/perf/a-11-exunit.md`), far inside 250 ms. Developer experience: an additive map
schema lets D-01–D-03 add fields without coordinated version bumps; `vm_started` and
`suite_aborted` turn ambiguous exits into the spec's states without parsing console text.
UI polish: W2's fields (assertion, frames with app for user/dependency boundaries, tags,
duration, seed, logs, formatted fallback) are all present.

## Consequences
- D-03 renders `assertion.left/right` (bounded strings, not terms); a structural term diff
  needs a later schema addition (e.g. a bounded type-tagged tree), which is additive.
- `formatted` costs ~0.4–0.5 ms per *failed* test in the VM (ExUnit's own formatting, which
  the CLI formatter does anyway); passed tests do not pay it.
- IO captured with `ExUnit.CaptureIO` is not in ExUnit's event; console output (stdout) is
  streamed separately by the runner.

## How to overrule
Change `formatter/lib/iridis/ex_unit/event.ex` and `crates/ide-exunit/src/event.rs`
together; a breaking change bumps `PROTOCOL_VERSION` on both sides (the host rejects
mismatches in the handshake, so a stale cached formatter build is recompiled because the
cache key includes the source hash, ADR 0092).
