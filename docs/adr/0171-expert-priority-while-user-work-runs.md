# 0171 — Expert yields to the user's compiles and tests: mechanism per OS, policy, interface

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-05, under spec §13.0 · **Tickets:** C-05 (T5; used by C-06, C-08, C-10)

## Context
T5: "user-triggered compiles and tests take priority over Expert's background compile". ADR
0011 D4 gave `ide-proc` `lower_priority`/`restore_priority`: Linux nice 10/19, the macOS Darwin
background state and the Windows priority class. It also recorded that unprivileged Linux
cannot undo a nice increase. C-05 has to decide three things: when to lower Expert, what to
do where it can't be restored, and how the job queue (`ide-mix`) reaches Expert's session
(`ide-lsp`) without `ide-lsp` depending on `ide-mix`.

## Research
All of this was measured on this machine (Linux 6.8, Ubuntu, 16 cores, no sudo; Elixir
1.20.5 / OTP 29.2; Expert from the A-10 cache) unless marked otherwise.
- **Linux nice is per thread.** `setpriority(PRIO_PROCESS, pid)` changes only the thread
  whose TID is `pid` (setpriority(2), "BUGS"). A three-thread Python process reniced that
  way read `[10, 0, 0, 0]` from `/proc/<pid>/task/*/stat`. The BEAM's schedulers already exist when
  Expert is lowered, so until now `lower_priority` changed only its main thread, which mostly
  sleeps. **Fixed:** `ide-proc` now sets every TID in `/proc/<pid>/task`. Test
  `priority_reaches_every_thread` reads `[10, 0, 0, 0, 0, 0]` without the fix and all 10
  with it. Threads created later inherit from their creator.
- **The BEAM escapes the owned tree.** `erl_child_setup` calls `setsid()` for itself and for
  every port program. Expert's engine node, where the compile CPU goes, runs in its own session. The process forest observed was:

  ```
  priority_overlap
  └─ beam.smp (manager; pgid = own)
     └─ erl_child_setup (own SID)
        └─ bash (own SID)
           └─ beam.smp (engine, ~240% CPU)
              └─ erl_child_setup → …
  ```

  The pgid/sid-based members list never included the engine. `lower_priority` and
  `restore_priority` now also apply to every live descendant by parent PID (`epmd` excepted).
  Those processes stay *not owned*, so they are neither stopped nor counted as leaks.
  *(Superseded by [ADR 0210](0210-unix-owned-trees-include-setsid-descendants.md): they are
  now owned, stopped and leak-checked; priority uses the same member list.)*
  Finding for the lead (A-07 area): stop and leak checks have the same blind spot on Unix.
  The engine exited with the manager in every run here, but a port program that ignores
  its stdin closing would outlive the tree.
- **Restorability.** `RLIMIT_NICE` is 0 and `CapEff` is 0 here. The kernel's `can_nice`
  refuses to lower nice again (the same applies to leaving `SCHED_IDLE`), so
  `restore_priority` fails with `PermissionDenied`. `ide_proc::priority_restorable()` now
  reports this up front by comparing `20 - RLIMIT_NICE` with our own nice and checking
  `CAP_SYS_NICE`. It is true on macOS and Windows: the Darwin background state and
  NORMAL / BELOW_NORMAL / IDLE are switchable by the same user (Apple and Microsoft docs;
  not run here).
- **Alternatives looked at on Linux.**
  - **Autogroup nice** (`/proc/<pid>/autogroup`). The owner can raise and lower it, but it
    only applies in the root task group. Here the session scope
    (`/user.slice/user-1000.slice/session-*.scope`) has the cpu controller enabled, so it
    has no effect.
  - **cgroup v2 `cpu.weight`.** Reversible without privilege, but only in a cgroup we own.
    That means a delegated `systemd --user` scope (`systemd-run --user --scope -p
    CPUWeight=`) and moving Expert's processes into it. That brings in a D-Bus/systemd
    dependency, and some distributions have no systemd. Not tried here.
  - **`sched_setattr` SCHED_IDLE.** Stronger than nice 19, but it has the same `can_nice`
    rule on the way back.
  - **SIGSTOP/SIGCONT duty cycling.** This stalls LSP replies and distribution heartbeats
    (`net_ticktime`) while stopped. Rejected.
- **macOS** (documentation only; no Mac here). `setpriority(PRIO_DARWIN_PROCESS, pid,
  PRIO_DARWIN_BG)` lowers CPU and I/O priority and confines the process to efficiency cores
  on Apple silicon. It applies to the whole process and is cleared by the same user.
  Whether children spawned later inherit it is **unverified**.
- **Windows** (documentation; compile-checked only). `SetPriorityClass` is process-wide and
  reversible without privilege, and children inherit BELOW_NORMAL/IDLE (ADR 0011).
  `PROCESS_MODE_BACKGROUND_BEGIN` applies only to the calling process. Two options for
  later: job-object CPU rate control (a weight) and EcoQoS (`ProcessPowerThrottling`).

## Alternatives

### D1. When Expert is lowered

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `PriorityPolicy::auto()`: `Dynamic{Low}` if `priority_restorable()` (lower when the first user compile or test starts, restore when the last ends); otherwise `Fixed{Low}` (lower once at registration, never raise)** | The user's job gets the CPU while it runs. Without restorability Expert always runs at nice 10, which costs Expert nothing on an idle machine (nice only matters under contention) | One call (`add_background`); the policy is visible (`priority_policy()`) | — | On Linux without privilege, Expert also yields to the user's *other* nice-0 work (browser, other builds): acceptable, since it is background indexing |
| B. Dynamic only; ignore restore failures | Same while it runs | — | — | After the first job Expert stays lowered anyway, but nobody knows: the state says "normal" |
| C. Linux: cgroup `cpu.weight` through a systemd user scope | Reversible and stronger | systemd and D-Bus dependency; delegation varies by distribution | — | Moves Expert's processes between cgroups; another layer to debug |
| D. Raise the user's job instead | Same effect | Needs privilege everywhere | — | Never: we only lower |

### D2. Coordination interface

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `ide_mix::jobs::Background` trait (`set_priority(Priority)`, also implemented for any `Fn(Priority)`). `ide_lsp::PriorityHandle` implements it by posting a command to the session thread. `JobQueue::add_background` registers it and a `Coordinator` counts the user CPU jobs running** | No lock across crates. The `/proc` scan runs on the session thread, not the job thread (2.9 ms p50 per lower with about 600 processes, release) | `ide-lsp` depends on nothing new. The GUI wires two objects together | Expert's restarted servers keep the current level (the session reapplies it) | — |
| B. `ide-lsp` depends on `ide-mix` and listens for job events | Same | A layering inversion for one call | — | Brittle |
| C. A trait in `ide-proc` | Same | `ide-proc` is about processes, not jobs | — | — |

### D3. Level

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `Low` (nice 10 / BELOW_NORMAL / Darwin BG)** | Test at 1.10–1.11× solo against 1.18–1.21× with no control (Measurements) | — | While the user's job saturates the CPU, Expert's LSP replies (completion, hover) still get about 110/1024 of a CPU's share, against 15/1024 at nice 19 (CFS weights). Latency was not measured | — |
| B. `Idle` (nice 19 / IDLE) | Test at 1.05–1.08× solo, 3–6 points better | — | During a long, saturating test run, Expert's replies may queue behind it (not measured) | — |

Low is chosen because both latencies matter. The test is the user's main task, and
completion while it runs is the second. Switching to Idle is a one-line change (see *How to
overrule*).

## Decision
D1 A, D2 A, D3 A. User CPU work is a `User`-origin job whose task compiles: `compile`,
`test`, `run` and so on, including test runs through `reserve`. Warm-on-open jobs (C-08) are
themselves lowered after spawn. `ide-proc` now lowers every thread (Linux) and every
`setsid` descendant (Unix) of the tree.

## Measurements
From `docs/perf/c-05-priority.md`: the Phoenix fixture with a CPU-bound test load, pinned to 4
logical CPUs on a shared machine, 7 interleaved trials. The figure is the test's wall time ÷ the
same trial's solo time (median):

| policy | off | low | idle | Expert CPU during the test (off → low) |
|---|---:|---:|---:|---:|
| Fixed (default here) | 1.18 | 1.11 | 1.05 | 10.9 s → 5.4 s |
| Dynamic (`--dynamic`) | 1.21 | 1.10 | 1.08 | 10.0 s → 6.4 s |
| Dynamic, before the per-thread fix (4 trials) | 1.16 | 1.15 | – | 9.7 s → 8.7 s |

Every `low` and `idle` trial beat the `off` run of its own trial. Lowering does not get the test
all the way back to solo, because `mix test` leaves CPUs idle at times and Expert uses them.

## Reasoning
1. **Performance.** A compile or test the user is waiting for is the latency that matters
   most while it runs. Expert's build is background work whose result appears later
   anyway. Lowering is free when there is no contention. The per-descendant fix makes lowering
   reach the engine node at all. The per-thread fix makes lowering reach a node that is
   already running: Expert CPU during the test went from 8.7 s before it to 6.4 s after it,
   against 9.7–10.0 s with no control.
2. **Developer experience.** One registration call. The policy is chosen from a capability
   check instead of a failed restore. No new crate edges and no systemd dependency.
3. **UI polish.** At nice 10 the LSP keeps a larger CPU share than at Idle, so it is less
   likely to stall diagnostics.
   The run dock can show "Expert yielding" from `JobQueue::user_work_running()`.

## Consequences
- Linux without `CAP_SYS_NICE` or `RLIMIT_NICE`, which covers most desktops: Expert runs at
  nice 10 from registration on, for good. That is documented in `crates/ide-lsp/README.md`.
- A restart of Expert keeps the current level: the session reapplies the last requested
  priority to the new server.
- Not verified at runtime: macOS (Darwin BG inheritance by children spawned later) and
  Windows. The ide-proc priority tests for both OSes run in the `cross-os` CI job (not on pull
  requests).
- If a cgroup backend is ever added, it goes behind the same `lower_priority`/`restore_priority`
  API, and `priority_restorable()` would then say true.

## How to overrule
Always dynamic: `JobQueue::with_policy(sup, PriorityPolicy::Dynamic { during: Priority::Low })`.
Off: `PriorityPolicy::Off`. Stronger: `Idle` in either. A cgroup backend: add it in `ide-proc`
(ADR 0011's "how to overrule").
