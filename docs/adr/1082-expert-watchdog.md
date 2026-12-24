# 1082 — A watchdog for an Expert that runs but is stuck or looping

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (EXP-03) · **Related:** ADRs 0082, 0245

## Context
Expert can get stuck without exiting, so ADR 0082's restart policy, which only sees a
closed stdout, never fires:
- the engine start timeout leaves the indexer running and the work-done progress never
  ends (expert-lsp/expert#1057, open);
- an incomplete `else do:` crashes the indexer, which then compiles and restarts in a
  loop (#1032, open);
- in 0.2.6 the search index is rebuilt from scratch on every save while the build fails
  (#1072, #1074).

The symptoms are a status bar that says "Expert: Building…" forever, a BEAM keeping a
core busy, and requests that time out one by one. The user has no sign that a restart
would help.

## Decision
The session thread runs a watchdog (`crates/ide-lsp/src/watchdog.rs`) for each server
process while it is ready. It checks every 10 s (`WatchdogPolicy::check_every`). The
server looks stuck when one of these holds:

| Condition | Default | Catches |
|---|---|---|
| Work in progress with no begin, report or end | 10 min | #1057: progress that never ends |
| Requests timed out in a row, with no answer in between | 3 (at 30 s each) | a hung engine behind a live manager |
| The same progress title begun again, with no `didChange` or `didSave` from Iridis | 6 times in 2 min | #1032: crash or rebuild loops |
| The server tree's CPU time at least 90 % of one core, with nothing in progress, no request waiting and no edit or save | for 3 min | silent loops (Linux: `/proc/<pid>/stat` of the owned tree; elsewhere this check is off) |

The session then emits `Event::Stuck { reason }` once, with a warning in the log, and
`Event::Unstuck` when the condition clears. It never restarts Expert itself: Expert may
still finish, and restarting a slow first build would throw the work away. The UI shows
**"Expert looks stuck. Restart?"** in the status bar, with a warning icon, plus a one-time
notice. A click opens Expert's details with the reason and the Restart button (ADR
0245). Requests are still sent. A restart, a crash or a new start clears it.

The bounds are generous on purpose. A first build of a large umbrella can go minutes
without a report, so the quiet bound is 10 min. #1072's reindex on every save comes from
saves, so it is excluded from the loop and busy checks. That cost is a known limitation,
not a hang.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Detect, report and offer Restart** | One process-table scan and a few `/proc` reads every 10 s while ready | The user learns why Expert stopped helping and has one click | A clear status instead of a spinner forever | A false positive costs a notice |
| B. Restart automatically | Same | A slow first build of a big project would never finish | Flapping | Data loss of Expert's work; loops with the restart policy |
| C. Nothing (status quo) | — | Spinner forever, a pegged core | — | — |
| D. CPU on every OS (Windows job accounting, macOS `proc_pidinfo`) | — | — | — | New platform code in ide-proc during the hardening window; follow-up |

## Tests
Fake servers in `crates/ide-lsp/src/tests.rs`:
- `watchdog_reports_progress_that_stops_moving`: begin, then a hang; Stuck, then Unstuck when it reports; one launch only.
- `watchdog_reports_a_server_that_stopped_answering`: 3 timeouts.
- `watchdog_reports_a_build_loop_without_edits`: 5 begin/end cycles.
- `watchdog_reports_a_busy_core_with_nothing_in_progress`: a fake CPU probe.
- `watchdog_is_quiet_on_a_healthy_server`: the defaults.

Plus unit tests of the verdicts and of `/proc` CPU reading (`watchdog.rs`). Main had no
detection at all: no event exists to wait for.

## How to overrule
`SessionConfig::watchdog` (`WatchdogPolicy`). A policy with very large bounds turns it off.
