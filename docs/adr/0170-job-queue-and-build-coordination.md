# 0170 — Job queue: one writer per build root, reservations, Mix-lock waits, job records

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-05, under spec §13.0 · **Tickets:** C-05 (used by C-06, C-08, C-10, C-13, D-*)

## Context
MX-03 (run Mix jobs, exact command, status, duration, exit, output; argument arrays),
MX-05 (the IDE never runs two of its own jobs that write the same build root at once; later
jobs queue *visibly*; contention with the user's CLI shows as "waiting for Mix" because every
supported Mix locks compiles, ADR 0050), §8.4 (every job records cwd/app, argv, toolchain
identity, `MIX_ENV`, env var names, run ID, source version, start/stop, exit), §9.2 (untrusted
runs nothing; builds are queued against their build root; no secrets in records) and T5.
ADR 0131 makes `TrustStore` the only issuer of `TrustedProject`, and ADR 0011 makes
`ide-proc`'s `Supervisor` the only spawner. Test runs are started by `ide-exunit`, whose
signatures this ticket must not change, so the queue cannot be the only thing that spawns.

## Research
- **What Mix writes.** `Mix.Project.build_path/1` is `MIX_BUILD_PATH` if set, else
  `MIX_BUILD_ROOT` (or the project's `:build_path`, default `_build`) joined with
  `[<target>_]<MIX_ENV>` (the target prefix only for non-host `MIX_TARGET`); umbrella children set
  `build_path: "../../_build"`, so they share the umbrella's root. `mix test` defaults to
  `MIX_ENV=test` through `preferred_envs`. Checked in the Elixir 1.20.5 sources shipped with
  the toolchain (`lib/mix/lib/mix/project.ex`, Apache-2.0; behaviour only, no code copied).
- **Mix's lock** (`lib/mix/lib/mix/sync/lock.ex`, 1.18+): a lock directory under
  `System.tmp_dir!()/mix_lock_user<uid>/<md5(path)>` with a TCP port file; the waiter
  connects to the holder and blocks until the socket closes. `on_taken` prints `Waiting for
  lock on the build directory (held by process <os pid>)` (or `deps directory`) to stderr,
  possibly again when the holder changes. **Nothing is printed when the lock is acquired.**
- **Output ordering.** stdout and stderr are two pipes read by two threads; a stdout chunk
  written microseconds before the lock message can be processed after it. A first version
  that resumed on any later output failed 13 of 40 stressed runs of its test (the state
  flipped back to "running" at once); see Decision D4.
- **Spawn cost.** `TrustedProject::spawn` → `posix_spawn` (ADR 0011): a job is started inside
  `submit` and is `Running` when it returns. Measured over 60 sequential submits of a `/bin/sh` fake
  on this 16-core Linux box under load 7–9: p50 0.32 ms, p90 0.67 ms, max 1.0 ms (debug);
  p50 0.33 ms, max 0.70 ms (release). That includes the spawn and the reader threads; the
  queue's own share was not separated. Three threads per running job (control,
  stdout, stderr) at 8 KiB read buffers; jobs are few (one per build root plus parallel envs).

## Alternatives

### D1. Unit of exclusion

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Build root = the directory Mix writes (`MIX_BUILD_PATH`, else `<MIX_BUILD_ROOT or build_path or _build>/<env>`), canonicalized** | dev and test run in parallel (a test run never waits for a dev compile) | Exactly MX-05's "(project, MIX_ENV, build path)" | Queue reasons are precise ("after compile (dev)") | `deps/` is shared across envs: two envs' `deps.get` rely on Mix's deps lock |
| B. One queue per project | Serializes dev compile and test run needlessly (seconds) | Simpler | — | — |
| C. No IDE queue, rely on Mix's lock | Same throughput | Jobs show "waiting for Mix" for the IDE's own jobs; no positions | MX-05 requires visible queueing | — |

### D2. Who spawns

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `submit` spawns `mix <task>` itself; `reserve` hands the build root to a component that spawns (ide-exunit, IEx), which attaches its run ID and finishes the reservation** | No extra process or hop | ide-exunit unchanged; one coordination model for both | Same states for tests and tasks | A holder that forgets `finish` holds the root until the `Reservation` drops (drop releases) |
| B. Queue wraps every runner (closures that spawn) | Same | Runners' blocking APIs inside queue threads; harder to cancel | — | Couples the queue to each runner's API |
| C. Change ide-exunit to spawn through the queue | Same | Forbidden by this ticket | — | — |

### D3. Duplicates

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A user job identical (argv, cwd, env, build root) to one still *queued* returns that job** | Never two identical compiles back to back (T5) | Handle semantics stay simple | Double-clicks do nothing visible | A job queued before a save runs after it anyway, so nothing stale is reused |
| B. Also coalesce with a *running* job | Saves more | Wrong: it started before the latest save | — | Runs stale sources |
| C. No coalescing | Extra compile per double-click | — | — | — |

### D4. "Waiting for Mix"

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Enter on the stderr message; leave on the next stderr line, or a stdout chunk read ≥ 100 ms after the message** | One substring search per stderr line | No lock-file polling | Correct in 40/40 stressed runs | A real stdout write within 100 ms of acquiring is noticed with the next output (Mix prints compile lines continuously) |
| B. Leave on any later output | — | — | Flips back at once (13/40 failures) | — |
| C. Poll the holder PID | Extra syscalls | — | Wrong when the holder releases the lock but keeps running (`mix test` compiles, then tests) | — |
| D. Merge stderr into stdout (one pipe) | One reader thread fewer | Needs a new `ide-proc` stdio mode in a hot crate | Truly ordered output | Loses the stream distinction for the run dock |

### D5. Threads

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. std threads: a control thread per job blocks on stdout EOF (then `wait`), two readers; events over `mpsc`; one `Mutex` + `Condvar` for state (ide-mix is not hot)** | Exit noticed at stdout EOF, not by 32 ms polling (ADR 0133's lesson) | No runtime; works with GPUI's executor or any other | Events carry positions and states | — |
| B. One reactor thread polling all jobs | Fewer threads | Polling latency or platform-specific readiness code | — | — |

## Decision
D1 A, D2 A, D3 A, D4 A (guard 100 ms), D5 A. Records (`jobs::Record`) carry every §8.4 field
plus origin, build root, queue and Mix-lock waits; env **names** only (a test asserts a
secret value never appears in a record's `Debug`). Trust: `submit`/`reserve` take the token
and a toolchain resolved trusted for the job's directory, or fail with `Untrusted` before
anything is queued; a token revoked while queued ends the job `Revoked { started: false }`;
`JobQueue::revoke(&Revocation)` stops the project's running jobs (the queue holds their
handles). Warm-on-open jobs are lowered after spawn (one-way is fine for a one-off job).

## Reasoning
1. **Performance.** Exclusion per build root keeps dev and test independent, so a user's test
   run never waits behind an IDE dev compile; coalescing removes duplicate compiles; the job
   thread blocks on stdout EOF so a finished job is noticed within microseconds instead of a
   polling interval; a whole `submit`, spawn included, measured 0.32 ms p50.
2. **Developer experience.** One API for jobs the queue spawns and jobs other crates spawn;
   no signature change in ide-exunit; trust enforced by types (ADR 0131); failure modes are
   values (`Outcome`), not panics.
3. **UI polish.** Every state the run dock needs exists as data and as an event: queued with
   position and the job ahead, waiting for Mix with the holder's PID, running, finished with
   outcome; the record answers "what exactly ran, with which toolchain".

## Consequences
- Checked against real Mix 1.20.5 (`crates/ide-mix/tests/jobs.rs`, `IRIDIS_ELIXIR_TESTS=1`). A CLI
  `mix compile` holding the build lock makes the queue's compile show `WaitingForMix { Build,
  held_by: <CLI pid> }` for about 3.7 s. When it gets the lock, it has nothing left to compile
  and exits silently, so `Finished` ends the wait (no `Resumed`). The run dock must treat
  either one as leaving the waiting state.
- The GUI must route test runs through `reserve` (checklist in `crates/ide-mix/README.md`).
- `JobKind::writes_build_root` is true for every kind today (conservative: `format` may
  compile plugins, `deps.get` rewrites `deps/`); a later ticket may exempt `format` without
  plugins.
- Non-host Nerves targets (`MIX_TARGET`) are not part of the key yet (Mix writes
  `<root>/<target>_<env>`); two targets of one env would wrongly share a lane (safe, slower).
- `MIX_OS_CONCURRENCY_LOCK=0` in the user's environment disables Mix's lock; contention with
  the CLI then is not detected (documented, not warned).

## How to overrule
Per-project queues: key lanes by `BuildRoot::project` instead of `dir`. No coalescing: drop
the duplicate check in `Inner::enqueue`. Ordered output: add a merged stdio mode to `ide-proc`
and drop the stdout guard.
