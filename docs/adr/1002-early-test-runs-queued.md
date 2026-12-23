# 1002 — A test run asked for while the project is still getting ready waits for it, instead of being dropped

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch D, under spec §13.0 · **Tickets:** D-01, F-03a · **Related:** ADRs 0950–0959 (batch B, which found it)

## Context
For the first 1–2 s after a trusted project opens, the toolchain is still being
resolved and the IDE's ExUnit formatter is still being compiled. Run All Tests (or any
Run Tests) in that window showed "Preparing the IDE's ExUnit formatter" and dropped the
request, so the user had to ask again. That is the moment a user most often asks: they
open the project and run its tests.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Queue one request while tests are coming (trusted, a folder open, the formatter not ready, and the toolchain still resolving or the formatter being prepared); run it when they are ready, or say why it cannot run** | none: a stored request | asked once, runs once | a notice says it will start | a newer request replaces the queued one; Stop cancels it |
| B. Disable the Run commands until ready | — | the user waits and asks again | greyed commands for a second, with no reason | the same complaint |
| C. Run without the IDE's formatter (plain `mix test`) | — | loses TEST RESULTS for that run | — | two kinds of run |

## Decision
A (`workspace_tests.rs`, `services.rs`).

- `Services::tests_coming()` is true when the folder is trusted and open, the formatter
  is not ready, and the toolchain is still being resolved or the formatter is being
  prepared (`formatter_preparing`, set when a usable toolchain is found and cleared when
  the formatter is ready or fails).
- `run_tests` saves files as usual, then stores the request
  (`TestsUi::queued: (folder, target, title)`) and shows "<title>: starts once test runs
  are ready (<why>)".
- Each services change calls `tests_run_queued`. It drops the request if the folder
  changed, waits while tests are still coming, runs it once they are runnable, or else
  says "<title>: not run: <why>" (a toolchain that cannot run tests).
- Stop Tests cancels a queued run ("<title>: cancelled before it started"). A second
  request replaces the first.
- An untrusted folder is unchanged: nothing is queued, and the trust prompt is shown.

## Consequences
- The journey probe reports `tests_queued`. The `failure-cockpit` journey types Run All
  Tests into the palette and presses Enter as soon as the folder is trusted and its tests
  are listed (about 0.2 s), before the formatter is ready (0.8–1.8 s). It requires the
  run to finish with results. In its log: the run was asked for while blocked by
  "Preparing the IDE's ExUnit formatter", then "ExUnit formatter compiled in 1160 ms"
  at 1789.6 ms, and "the queued run started: Run all tests" at 1790.1 ms.
- Whether the Enter lands before the formatter is ready depends on how fast the palette
  opens under load. In a later full run the formatter won the race, and the journey noted
  it. The run must finish either way, so a dropped request fails the journey whenever the
  Enter lands early. A deterministic GUI test would need a hook to hold the formatter
  back. That is not added in the hardening window.

## How to overrule
Remove the `tests_coming` branch in `run_tests`. Early requests are then dropped with
the reason, as before.
