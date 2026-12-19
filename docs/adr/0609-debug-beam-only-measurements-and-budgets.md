# 0609 — BEAM-only measurements, and proposed budgets

**Status:** accepted. Lead note (2026-12-19): the two proposed budgets are deferred to ticket P-09, because no perf driver emits `debug.history_overhead` or `debug.raise_stop` yet. They will be applied once one does.  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0430, 0491, 0602, 0605, 0606, 0607

## Context
The ticket asks for the history overhead to be measured. The other BEAM-only paths
(callers, the raise stop, crash events) have latencies the user feels. `perf/*.toml` is
protected: budgets are proposed here for the lead.

## Measurements
The gated acceptance test `crates/ide-debug/tests/beam_elixir.rs` (`beam_only_on_phoenix`)
ran on a copy of the phoenix fixture, OTP 29.2, Elixir 1.20.5, release host build, on the
shared Linux box. The load average is given because other agents' builds share it.

| What | Result | Load |
|---|---|---|
| History overhead per `GenServer.call`, p50 added (ADR 0605) | +3.9 / +4.9 / +5.3 / +6.1 / +6.9 / +9.1 µs | 8.8 / 7.9 / 10.2 / 8.6 / 2.8 / 25 |
| History overhead, p99 added | +1.6 to +32 µs | same |
| CALLERS answer (request to snapshot) | 0.6–1.4 ms | 8–25 |
| Raise stop (HTTP request to STOPPED decoded) | 8.2–33 ms | 8–25 |
| Crash event (crash to CRASHED decoded) | 149–158 ms (100 ms is the merge window) | 8–25 |
| Recorder's re-arm scan, 1,300 loaded modules | 0.44 ms (`erlang:loaded/0` + MD5s) | idle |
| Idle cost with BEAM features on, nothing recorded | none measured beyond the logger handler's per-error check | — |

The test asserts the overhead is at most +25 µs at p50. That is loose on purpose: the
shared box swings 2–3x with load.

## Decision
- Keep the gated test's numbers on stderr for now, as DBG-05 does.
- Propose two budgets, to be added once the perf harness runs the gated scenario. The
  metrics are not emitted to `perf/results` yet; the harness needs a driver like
  `IRIDIS_PERF_DEBUG`'s.

```toml
# Call history overhead (DBG-07; ADR 0605): the median added latency of a
# GenServer.call to a process whose call history is being recorded, against the same
# calls unrecorded (4,000 calls, one every 100 µs, phoenix fixture, OTP 29). Measured
# +3.9 to +9.1 µs at load 3-25 on the shared Linux box.
[[budget]]
metric = "debug.history_overhead"
fixture = "phoenix"
percentile = 50
unit = "us"
threshold = 15.0

# Raise stop (DBG-07; ADR 0602): an HTTP request to a controller action that raises, with
# break on raise on, until the STOPPED event (reason raise) is decoded in the model.
# Includes the request's own work until the raise. Measured 8-33 ms.
[[budget]]
metric = "debug.raise_stop"
fixture = "phoenix"
percentile = 95
unit = "ms"
threshold = 50.0
```

## Alternatives
- **Budget the crash event too.** Rejected for now: its latency is dominated by OTP's
  report path and our 100 ms merge window. That is a design constant, not a regression
  signal.
- **Budget p99.** Rejected: on a shared box the p99 tracks scheduler noise more than our
  code.

## Consequences
- Until the lead adds the budgets, a regression shows only as the gated test's +25 µs
  assertion failing.
