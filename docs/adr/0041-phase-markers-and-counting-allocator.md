# 0041 — Phase markers, trace format and the counting allocator

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 · **Tickets:** A-02, A-13

## Context
A-02 asks for `ide-perf` phase markers with a zero-cost-when-disabled API (`mark(Phase)`)
writing to a lock-free ring buffer, trace export in a documented format, and a counting
global allocator with an assertion macro for test builds. The GUI (`ide-ui`, being built in
parallel) will call `mark()` from its first-frame callback (A-13); later tickets may mark
per-keystroke phases (`edit.input`), so the marker sits on hot paths.

## Research
- Compile-time gating: a cargo feature makes `mark()` an empty `#[inline(always)]` function.
  Measured with Callgrind: a loop with 1000 `mark()` calls costs exactly the same 5,005
  instructions as the loop without them. With the feature on and tracing off at runtime:
  +3 instructions per call (one load, test, branch); tracing on: ~111 (clock read, two
  atomic read-modify-writes, three stores).
- Ring designs: (a) drop-newest when full (simple, keeps startup events, loses the latest
  `s2f.*` cycles in a long session); (b) overwrite-oldest with a per-slot sequence word
  (seqlock), writers wait-free. A plain seqlock can tear a slot if a writer is lapped while
  preempted; taking the slot with a compare-exchange and dropping the event when it is
  held, or already holds a newer event, prevents that at the cost of one CAS.
- Trace formats: Chrome trace event JSON opens directly in Perfetto and `chrome://tracing`
  and is trivial to write without dependencies; Perfetto protobuf is more compact but needs
  a protobuf encoder; a custom binary format needs its own viewer.
- Timestamps: `ts` in Chrome traces is microseconds as a float; Perfetto parses doubles, so
  epoch-based values lose sub-microsecond precision. Relative timestamps from a zero (the
  launch) stay exact.
- Allocation counting: a `#[global_allocator]` wrapper with global atomics sees every
  thread, so parallel tests interfere; thread-local counters with `const` initialisation
  and no destructor can be touched from inside the allocator without allocating. Installing
  the allocator from the crate via a feature would silently replace the allocator of every
  test binary that links `ide-perf` with the feature (feature unification).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Feature-gated `mark()`; static 4096-slot overwrite-oldest ring with CAS-claimed slots; Chrome JSON, launch-relative ns; explicit `#[global_allocator]` in each test binary with thread-local counts | 0 instructions off; ~3 when compiled in but idle; no allocation, no lock, no startup cost (ring is zero-initialised static memory) | Opens in Perfetto with no tooling; `assert_allocs!(0, ‖ …)` reads like the rule it enforces | Traces readable by the founder in a browser | One CAS more than a plain seqlock |
| B. Same, drop-newest ring | Same | Same | — | Long sessions lose their latest save→feedback cycles |
| C. `tracing` crate spans + subscriber | Dynamic dispatch and callsite registration on every marker | Familiar API; rich ecosystem | Many viewers | Not zero-cost when compiled in; pulls dependencies into every crate |
| D. Perfetto protobuf output | Smaller files | Needs protobuf encoder dependency | Same viewers | — |

## Decision
Option A.

- **API:** `ide_perf::init()` (first thing in `main`; reads `IRIDIS_TRACE`, records
  `Phase::ProcessStart`), `ide_perf::mark(Phase)`, `ide_perf::finish_if(Phase) -> bool` (the
  harness asks the app to write its trace and quit at a phase, `IRIDIS_TRACE_EXIT_AFTER`).
  All three compile to nothing without the `trace` feature. `trace::start(TraceConfig)` and
  `trace::finish()` for programmatic use. Phases: process start, first frame, workspace
  restored, file visible (`ttw.s1`), syntactic index ready (`ttw.s2`), Expert ready
  (`ttw.s3`), first runnable (`ttw.s4`), save issued, diagnostics shown (`s2f.diag`), test
  result shown (`s2f.test`), app reflected (`s2f.app`); `Phase::metric()` maps them.
- **Ring:** 4096 static slots, overwrite-oldest, dropped count reported in the trace.
- **Clock and format:** monotonic `Instant`; the zero is the launcher's spawn time when given
  (`IRIDIS_TRACE_LAUNCH_UNIX_NS`), so `ttw.*` include process creation; Chrome trace JSON with
  exact integer nanoseconds in `args.ts_ns` (format documented in
  `crates/ide-perf/src/trace.rs`, versioned by `FORMAT_VERSION`).
- **Allocator:** feature `counting-alloc` exposes `alloc::CountingAlloc`; each test binary
  installs it explicitly. Counts are thread-local and only inside the measured closure.
  `assert_allocs!(n, f)` is exact (fails on improvement too, so gains are locked in);
  `assert_allocs!(<= n, f)` is an upper bound. A missing allocator panics instead of passing.
- **`ide-perf` becomes a hot crate** (`perf/hot-crates.toml`): markers run on UI and, later,
  keystroke paths. Its code complies with the hot rules without exceptions (benchmark files
  carry the harness `HOT-OK` allowance).

## Reasoning
Performance first: zero instructions when compiled out is verified, not assumed, and the
compiled-in cost is small enough to ship markers in release builds later if wanted. Static
storage means tracing adds nothing to `ttw.s1` itself. Developer experience: no
dependencies, Perfetto for viewing, and a test macro that states the steady-state rule
directly. Overwrite-oldest serves long sessions; startup needs about ten slots of 4096.

## Consequences
- `ide-ui` adds `trace = ["ide-perf/trace"]`, calls `init()` in `main`, `mark()` at each phase
  and `finish_if()` after it; A-13 adds its scenarios to `perf/e2e.toml`.
- Allocations on threads other than the measuring one aren't counted; tests of
  multi-threaded paths must measure on the worker thread.
- Adding a phase appends a variant (discriminants are stable); renaming one bumps
  `FORMAT_VERSION`.

## How to overrule
Switching to drop-newest is a change to `Ring::push`; another format is a new writer in
`trace.rs` plus `read_trace` in `xtask/src/perf/e2e.rs`. Removing `ide-perf` from the hot list
is a one-line change to `perf/hot-crates.toml` and deleting `crates/ide-perf/clippy.toml`.
