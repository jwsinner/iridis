# 0394 — PROCESSES: the first 2,000 PIDs from the process iterator, rows read by up to four readers

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for P-07, under spec §13.0 · **Tickets:** P-07 (helper side of ADR 0292's PROCESSES)

## Context
With the UI-thread wait removed (ADRs 0390, 0392), the refresh span is the worker's time,
and almost all of that is the VM's answer (ADR 0391's breakdown). The full refresh's long
pole is the 2,000-row process table: on llvmpipe, VM 8.2–9.6 ms, then 1.2 ms of decode on
the host and 0.3 ms of model update. Under load from other lanes (load average 30–39 on 16
cores) the VM's part doubles or triples, and that is what misses 25 ms at p95. Measured in
the helper on OTP 29.2 with 10,000 idle workers (A/B in one VM, medians of 21):

| Step of a full PROCESSES answer | Time |
|---|---:|
| `erlang:processes()` (all 10,000 PIDs, then `length/1` and the first 2,000) | 1.4–1.9 ms |
| 2,000 rows, one reader (`process_info` with 11 items; the signal items wait for each target, ~3.3 µs per process) | 6.6–6.8 ms |
| the same rows in 2 / 4 / 8 readers | 5.2 / 3.6 / 3.7 ms |
| OTP 28+ `erlang:processes_iterator/0` + `processes_next/1` for the first 2,000, `process_count` for the total | 0.11 ms |

An item-by-item check showed that the signal items cost the time, ~2.3 µs each when read
alone. One `process_info` call per row already reads them in a single signal.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. The first `limit` PIDs from the iterator when the VM has it (OTP 28+, `error:undef` falls back to `erlang:processes()`), and rows read by up to 4 linked reader processes (≥ 256 rows), reassembled in PID order; delta answers decide changed rows first, read those in parallel, then assemble in order** | Full answer in the VM: 4.7–10.3 → 3.1–7.4 ms; incremental: 1.25–1.35 → 0.64–0.72 ms | Protocol and answers unchanged; same budget cut; readers die with the request's worker on cancel or deadline | — | Up to 4 short-lived processes per request in the user's VM, and the rows are copied once between processes (~270 KB) |
| B. Iterator only | −1.5 ms on every PROCESSES answer | Smallest change | — | Leaves the row reads, the biggest part |
| C. Fewer items per row (no current function) | Large | — | The table loses its "current function" column | Spec §8.8.2 lists it |
| D. Cache rows across refreshes in the helper | Only helps unchanged rows, which the delta already skips | More state | — | — |

## Decision
Option A, in `iridis_helper_ops`: `first_processes/1`, `read_rows/3`, `read_row/4`,
`read_chunk/2`, `chunks/2`, `changed/2`; the reader count is `?ROW_READERS` (4, at most
`schedulers_online`), from `?PARALLEL_ROWS` (256) rows. The calls to the OTP 28 functions go
through a variable module, so the beams still compile with OTP 27's `erlc` under
`+warnings_as_errors` (ADR 0105) and run on OTP 27, where they fall back.

Differences from before, none visible to the host:
- The total is `process_count`, read next to the walk rather than from the same list. The
  iterator is not a snapshot either: processes born or gone during the walk may or may not
  appear, as with any listing of a live VM.
- Rows past the byte budget are read and then dropped, where before reading stopped at the
  budget. With 2,000 rows the default 1 MiB budget is never reached (~270 KB).
- Delta answers read every stamp first, then the changed rows. Before, the two were
  interleaved. A process that changes between the two reads is caught by the next refresh,
  as before.

## Consequences
- Interleaved `runtime-otp-lab-10k` rounds under load 26–39 (llvmpipe): `full` p50
  15.8 / 9.5 ms with readers against 20.2 / 13.1 without them (ADR 0395 and the iterator
  in both), and 20.4 / 31.8 ms for ADR 0390 alone. The table in docs/perf/p-07-refresh-tail.md
  has the final rounds.
- The gated tests (`IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime -- --ignored`) pass,
  including the incremental-equals-full and 10,000-process limit tests.
- The helper's beams changed (`cargo xtask helper`; `--check` passes), so the install
  directory's hash changes and the next Run installs them once.
