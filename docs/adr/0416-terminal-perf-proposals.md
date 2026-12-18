# 0416 — Proposed: `ide-term` as a hot crate, and a terminal-flood UI budget

**Status:** accepted (the lead applied the hot-crates entry, the budget and the library manifest entry at merge)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06

## Context
`ide-term` parses every byte a terminal receives, on the session's reader thread, and
builds the frame the UI draws (ADR 0412). It already follows the hot-path rules (its
`clippy.toml` is a copy of `perf/hot-clippy.toml`, the two `// HOT-OK` exceptions are in
examples and the gated test), but `cargo xtask check-hot` only enforces the rules for
crates listed in `perf/hot-crates.toml`.

The failure a user notices in a terminal is the window freezing while a program floods
it (a log, a compile, `cat` of a big file). The `IRIDIS_PERF_TERMINAL` driver measures
that: a 10 ms timer on the UI thread, and how late it wakes while 50 MB stream through a
TERMINAL tab (`docs/perf/c-06-terminal.md`). Throughput itself (43–52 MB/s through the
GUI at load ~17) has no unit in the budget schema, and the lateness is what a keystroke
waits.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. List `ide-term` in `hot-crates.toml`; add a p99 ≤ 33 ms (two 60 Hz frames) budget on the flood's UI-timer lateness** | Guards the parse and frame code against `HashMap`/`Mutex`/`format!` creep, and the UI against a flood regression | One line and one budget entry | — | The budget's measurement is a driver log line until a perf-e2e scenario records it |
| B. Budget throughput (MB/s) | — | Needs a new unit in the schema | — | Throughput can rise while the UI stalls |
| C. No budget | — | — | — | A regression that freezes the window ships unnoticed |

## Decision (proposed)
Option A. Exact text for `perf/hot-crates.toml`:

```toml
crates = ["ide-doc", "ide-index", "ide-search", "ide-proc", "ide-perf", "ide-runtime", "ide-fs", "ide-git", "ide-term"]
```

Exact text to append to `perf/budgets.toml`:

```toml
# Terminal flood (C-06, ADR 0416): how late a 10 ms timer wakes on the UI thread while
# `exec cat` of 50 MB of mixed text (SGR colour, UTF-8) streams through a TERMINAL tab
# (what a keystroke waits). Measured by the IRIDIS_PERF_TERMINAL driver
# ("perf: terminal.cat UI timer lateness" log line), release build, library fixture open.
# 2026-12-18 at load ~17: p99 8.6-20.4 ms (llvmpipe), 18.4-23.6 ms (Intel).
[[budget]]
metric = "terminal.flood.ui_lateness"
fixture = "library"
percentile = 99
unit = "ms"
threshold = 33.0
```

## Consequences
- `ide-term`'s clippy run already uses the identical `clippy.toml` and is clean with
  `-D warnings`, so listing it should keep `cargo xtask check-hot` green (not run with the
  line added: the file is protected).
- A perf-e2e scenario for the flood is a follow-up (the driver quits by itself when the
  PTY closes, as the other drivers do).
