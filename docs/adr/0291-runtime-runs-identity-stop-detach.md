# 0291 — Runtime runs: one `RuntimeRun` per launch, states that say why, stop versus detach

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-01

## Context
RT-01: launch instrumented or plain; show node name or "distribution disabled", versions,
uptime and connection state; stop and detach leave no owned processes; when the helper
fails to load, the app still runs and the UI says why. A-12 gave `RuntimeListener::launch`
(spawn through the trust token) and `accept` (attach); nothing tied the VM process, the
listener, the session and the reason for being uninstrumented together, so the GUI would
have had to.

## Research
- Ways to end up uninstrumented, from A-12's tests and the helper: (1) the user chose plain;
  (2) the helper never connected (firewall/endpoint software, wrong `ERL_AFLAGS` quoting,
  a command that is not a BEAM, `elixir` scripts that exit early) — the helper prints one
  `iridis_helper: …` line on stderr when it can; (3) the HELLO/WELCOME exchange failed;
  (4) the connection ended while the VM keeps running (helper crashed or was killed);
  (5) the helper's files are missing.
- (5) is not benign: `erl -s iridis_helper start` with the module absent aborts the boot
  (`init` terminates with `{undef, …}`), so the app would not start at all. Checked by
  hand on OTP 29; `HelperDist::is_complete` is one `stat` per beam.
- Identity: the listener's session id (random, per launch), ide-proc's `RunId`, the root
  OS pid. The VM's own OS pid (INFO `os_pid`) equals the root pid for `mix`/`elixir`/`erl`
  on Linux (the scripts `exec`); on Windows `erl.exe` may start `beam.smp` as a child, so
  both are kept.
- Stop vs detach: ide-proc's `OwnedProcess::stop` stops the whole tree (process group /
  job object) and reports what is left; the helper's DETACH stops its workers, removes its
  node monitor and closes the connection.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `RuntimeRun` owns VM, listener and session; `poll()` advances a state machine; `Uninstrumented` carries the reason** | `poll` is non-blocking (a zero-timeout accept, `try_wait`, drain events) | One object for the GUI; every state renderable; tests drive it headless | Banner text comes with the state | — |
| B. Keep separate pieces; GUI composes them | Same | Every consumer re-implements timeouts and reasons | Inconsistent messages | Easy to forget (5) and brick a launch |
| C. Background thread per run that blocks on accept | A thread per run | Callbacks into the UI | — | Lifetime and shutdown races |

## Decision
Option A (`crates/ide-runtime/src/helper/run.rs`):

- `RuntimeRun::start(sup, trusted, cwd, spec, dist, RunOptions { mode, stdio, attach_timeout })`
  refuses when the trust token does not cover `cwd`; `Instrumented` injects the helper
  (A-12 rules), `Plain` removes the instrumentation variables (`plain_spec`). Pipes or PTY.
- An instrumented start with an incomplete `HelperDist` starts plain with
  `Uninstrumented::AttachFailed("the runtime helper's files are missing; started without it")`;
  `RuntimeListener::launch` returns `LaunchError::HelperMissing` in the same case.
- States: `Starting`, `Attached`, `Uninstrumented(Plain | NotConnected { helper_said } |
  AttachFailed(..) | HelperGone(..))`, `Detached`, `Exited(..)`, `Stopped { remaining }`.
  `note_output` keeps the first `iridis_helper: ` line (≤ 512 bytes, the helper's own text,
  never application output) for `NotConnected`.
- `status()` is the RT-01 header (`RunStatus`), with the node name following the node table
  once distribution starts after attach (ADR 0296).
- `detach(timeout)` ends the session (VM keeps running, still owned); `stop(opts)` detaches
  for at most 1 s, then stops the tree and records `remaining`.

## Reasoning
1. **Performance.** Nothing blocks the UI thread: `poll` is a handful of non-blocking calls;
   `wait_attached` exists for worker threads and tests. The helper's idle cost is measured
   (docs/perf/e-runtime.md: one process, ~18 KB, about one reduction per 2 s while idle).
2. **Developer experience.** One object to hold per run; every RT-01 state and reason is an
   enum value with text; the never-inject-a-missing-helper guard removes a failure that would
   look like the user's app crashing at boot.
3. **UI polish.** The banner can name the actual cause (the helper's own stderr line when it
   printed one) instead of a generic "not connected".

## Consequences
- Acceptance tests: `phase_e::e01_*` (instrumented header, detach leaves no helper process,
  registration or cache table; stop leaves nothing; plain and missing-helper runs) and the
  unit test `instrumented_run_that_never_attaches_times_out_and_stops`.
- Not covered: attaching to VMs the IDE did not start (out of scope for alpha).
