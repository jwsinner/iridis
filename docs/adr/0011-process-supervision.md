# 0011 — Owned-process supervision: PTY, process trees, stop escalation, priority

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-07, under spec §13.0 (lead agent reviews) · **Tickets:** A-07 (used by C-01, C-05, C-06, RT-01)

## Context
A-07 needs one UI-independent crate (`ide-proc`, a hot crate) that starts, signals,
deprioritizes and cleans up child process trees identically on Linux, macOS and Windows,
hosts PTY sessions (IEx, terminal), never kills `epmd` (spec §1.3, §9.2) and records every
spawn (§8.4, C-01). Five decisions were needed: PTY implementation, how a tree is defined and
created on each OS, the stop sequence and its timings, the priority mechanism, and the API
style.

## Research
- **portable-pty 0.9.0** (wezterm), MIT. Dependencies: anyhow, downcast-rs, filedescriptor,
  libc, log, nix 0.28, serial2, shell-words; on Windows winapi 0.3, winreg 0.10,
  shared_library, lazy_static, bitflags 1. It creates the child itself (Unix: fork with
  `setsid` + `TIOCSCTTY`; Windows: `CreateProcessW` with `EXTENDED_STARTUPINFO_PRESENT`, not
  suspended). There is no hook to create the Windows child suspended, so a Job Object could
  only be assigned after the child already runs and may have spawned grandchildren.
- **std `CommandExt::raw_attribute`** (which would allow `PROC_THREAD_ATTRIBUTE_JOB_LIST` or a
  pseudoconsole through std) is still unstable in Rust 1.98 (issue 114854). `creation_flags`
  is stable, so std can create a pipe-mode child `CREATE_SUSPENDED`; std does not expose the
  thread handle, so the thread is resumed through a Toolhelp thread snapshot (documented API).
- **std on Windows** only appends `.exe` when searching `PATH`, so `Command::new("mix")` does
  not find `mix.bat`.
- **epmd on Unix, observed** with OTP 29.2 on this machine: `erl -sname x` runs
  `epmd -daemon`, which double-forks and calls `setsid`: `epmd` ended with PPID 1, its own
  session (SID 2514583 ≠ the BEAM's 2514565) and survived a SIGKILL of the whole owned tree.
- **epmd on Windows** (erts `erlexec.c`, `start_epmd`): started with
  `CreateProcessW(..., DETACHED_PROCESS, ...)`, no `CREATE_BREAKAWAY_FROM_JOB`. `DETACHED_PROCESS`
  drops the console but not job membership, so `epmd.exe` lands in the node's job and
  `TerminateJobObject` or `KILL_ON_JOB_CLOSE` would kill it. To be confirmed on the Windows
  runner by `tests/windows.rs` (stand-in) and `tests/elixir.rs` (real `erl.exe`).
- **BEAM and SIGTERM, observed:** a SIGTERM sent right after the node registers with epmd (still
  booting) is dropped: the VM had installed its handler but nothing acted on it, and the stop
  needed SIGKILL after the full grace period. A second SIGTERM one second later stopped it
  cleanly (`init:stop/0`) in about 1.1 s. SIGTERM sent after boot stops the node in about 100 ms.
- **Ctrl+C in a PTY-hosted `iex`, observed:** writing ETX (0x03) to the PTY reaches the BEAM
  break handler (`BREAK: (a)bort (A)bort with dump (c)ontinue ...`).
- **Linux priority:** `RLIMIT_NICE` is 0 (soft and hard) on this Ubuntu machine, as on most
  desktop distributions. Without `CAP_SYS_NICE`, nice can be raised (priority lowered) but not
  lowered again. `SCHED_IDLE` has the same rule on the way back (kernel `can_nice` check).
  `sched_autogroup_enabled` is 1: nice only competes within one session's autogroup. Pipe-mode
  trees stay in the IDE's session, so Expert and user-triggered compiles (both IDE children)
  do compete by nice.
- **macOS priority:** `setpriority(PRIO_DARWIN_PROCESS, pid, PRIO_DARWIN_BG)` puts a process in
  the background band (CPU and I/O throttled) and can be cleared by the same unprivileged
  user. **Windows:** `SetPriorityClass` between NORMAL, BELOW_NORMAL and IDLE needs no
  privilege; children of BELOW_NORMAL/IDLE processes inherit the class.
- **Windows console events:** `CREATE_NEW_PROCESS_GROUP` makes a child ignore CTRL_C, so only
  CTRL_BREAK can target its group, and only from a process attached to the same console. A
  GUI IDE has no console. A group ID that names no live group is reported (Python `os.kill`
  issue reports) to behave like 0, signalling the whole console, the IDE included.

## Alternatives

### D1. PTY implementation

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. portable-pty 0.9 | Same syscalls; extra dependency tree (nix, winapi, anyhow, log...) | Battle-tested on Windows; less code here | — | Windows job assignment races the child; spawn path cannot share pipe-mode tree code |
| **B. Own thin layer: `posix_openpt`/`openpty` + std `Command` on Unix; ConPTY via `windows-sys` with our own `CreateProcessW`** | Minimal: two FFI crates already in most graphs; `O_CLOEXEC` PTY fds on Linux | Same tree model for PTY and pipe spawns; ~400 lines to own | — | Windows code verified only by the Tier 2 runner (written from Microsoft's ConPTY sample and the std/wezterm/Alacritty patterns) |
| C. Separate crates per OS (e.g. `conpty`, `pty-process`) | Similar to B | Several APIs, inconsistent semantics | — | More licenses to track |

### D2. Owned-tree definition and creation

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Unix: pipe mode `process_group(0)`, PTY mode `setsid` + `TIOCSCTTY`; members = PGID or SID equals root PID. Windows: Job Object (`KILL_ON_JOB_CLOSE`, `BREAKAWAY_OK`, `DIE_ON_UNHANDLED_EXCEPTION`), child created `CREATE_SUSPENDED`, assigned, resumed** | Pipe mode keeps std's posix_spawn fast path (no fork of a large IDE); `killpg`/`TerminateJobObject` are atomic | One rule per OS, matches spec §1.3 exactly | No WER dialogs for crashing children | Processes that `setsid` themselves escape on Unix, like `epmd`; equally, `BREAKAWAY_OK` lets processes that explicitly break away escape on Windows (parity) |
| B. `setsid` for every spawn | Forces fork + exec (no posix_spawn) | Same | — | — |
| C. Track by parent-PID ancestry | Scans and races with reparenting | Complex | — | Misses daemonized children differently per OS |
| D. Windows `PROC_THREAD_ATTRIBUTE_JOB_LIST` | Atomic, no Toolhelp scan | Needs unstable std or a hand-written pipe-mode `CreateProcessW` | — | Windows 10 1607+ only |

### D3. Stop sequence and timings

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Graceful request; poll with 1 → 32 ms backoff; on Unix repeat SIGTERM every 1 s; force after 5 s; wait ≤ 2 s; report graceful/forced and leftovers** | Fast exits noticed within ~1–2 ms; ≤ ~30 wake-ups/s while waiting | One call, bounded, explicit report | Cancel completes in ≈ 100 ms for a booted BEAM | A program that treats a second SIGTERM as "exit now" exits sooner, which is the intent anyway |
| B. Single SIGTERM | — | — | — | Lost boot-time SIGTERM costs the full 5 s and a forced kill (observed) |
| C. Grace 10 s (Docker) or 90 s (systemd) | — | Slow cancels | Feels hung | — |
| D. Grace 2 s | — | — | Snappier | Kills a Phoenix app mid-drain (Plug.Cowboy drainer and OTP worker shutdown default to 5 s) |

Windows graceful request: PTY trees close the pseudoconsole (CTRL_CLOSE_EVENT to every
client, on a background thread because older builds block in `ClosePseudoConsole`); pipe
trees get CTRL_BREAK to the group when the IDE shares a console and the root is alive,
plus WM_CLOSE to visible top-level windows. When nothing can be delivered (GUI IDE,
console app), the stop escalates immediately and reports `graceful_delivered = false`
instead of waiting 5 s for nothing. Rejected for that case: `AttachConsole` to the child and
send CTRL_BREAK (process-global console state; the event can reach and kill the IDE itself);
giving the IDE a hidden console (`AllocConsole` flashes a window); running every child under
a ConPTY (merges stdout and stderr, costs a conhost per job).

`epmd`: if it is in the tree (Windows, or a non-daemonized epmd on Unix) the tree is signalled
process by process instead of by group/job, `epmd` is left alone, and on Windows
`KILL_ON_JOB_CLOSE` is cleared before the job handle is closed so closing it cannot kill
`epmd`.

### D4. Priority

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Linux nice 10/19; macOS Darwin background; Windows priority class. Applied to every current member; restore = the saved original; Linux restore may fail with PermissionDenied** | Effective where it matters (IDE children compete within one autogroup) | Simple, honest error | — | On Linux a lowered tree stays lowered (relative to other IDE children only) |
| B. SIGSTOP/SIGCONT the background compile | Strongest | Reversible | — | Expert's LSP stalls; a pause longer than `net_ticktime` (60 s) splits Expert from its engine node |
| C. cgroup v2 `cpu.weight` through systemd D-Bus (transient scope) | Best on Linux, reversible, unprivileged | Needs a D-Bus client (zbus, MIT) and systemd | — | Not every distro runs a user manager |
| D. `SCHED_IDLE` | Strong | Same restore restriction as nice | — | — |

### D5. API style

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Synchronous API, no async runtime; callers run blocking calls on their own threads** | No runtime, no per-process task; syscalls only | Works with any executor (GPUI's or Tauri's) | — | Caller must not call `stop` on the UI thread |
| B. tokio-based | Runtime cost and dependency weight | Ties the core to one executor | — | — |

## Decision
D1 B, D2 A, D3 A (grace 5 s, kill wait 2 s, SIGTERM repeat 1 s, all configurable through
`StopOptions`), D4 A, D5 A.

## Reasoning
Performance first: the own PTY/spawn layer keeps the pipe-mode spawn on posix_spawn, gets
atomic Job Object assignment and close-on-exec PTY descriptors, and adds no dependency beyond
`libc`/`windows-sys`. Group/job signalling is atomic with respect to forks inside the tree.
Polling backoff notices fast exits within milliseconds without spinning. Developer experience:
one model per OS that matches the spec's definition, one bounded `stop` call that says what
happened, and the same behaviour for PTY and pipe spawns; bare program names find `.bat`/`.cmd`
on Windows. The accepted risks are that the Windows implementation is only proven on the
Tier 2 runner, and that Linux cannot raise priority back without privilege.

## Consequences
- C-05 must treat Linux `restore_priority` failure as expected; if measurements show nice is
  not enough, D4 C (systemd scope + `CPUWeight`) is the follow-up.
- RT-01/A-08 on Windows: epmd started by `erl.exe` lives in the node's job and is spared by
  name; a cleaner follow-up is to start `epmd -daemon` unowned before the first named node
  (needs a `Supervisor::spawn_detached` that is still audited).
- Unix has no `KILL_ON_JOB_CLOSE`: if the IDE crashes, owned trees survive. Follow-up (F-phase):
  record live tree IDs in a run file and reap them at next launch.
- Graceful stop of a BEAM on Windows has no signal equivalent; RT-01 should stop instrumented
  VMs through the runtime helper (`init:stop/0`) before calling `stop`.
- A process that daemonizes itself (other than epmd) escapes leak checks on Unix, by design of
  the spec's definition.

## How to overrule
- PTY via portable-pty: replace `sys/*/pty.rs`; on Windows assign the job after spawn (accepting
  the race) and keep the rest of the crate.
- Different timings: change `DEFAULT_GRACE`, `DEFAULT_KILL_WAIT`, `DEFAULT_RESEND` in
  `crates/ide-proc/src/lib.rs`; callers can already pass their own `StopOptions`.
- Priority via cgroups: add a Linux backend for `lower_priority`/`restore_priority`; the public
  API does not change.

## Revisions

### R1 (2026-12-18): first Tier 2 run (CI run 50199601508), fixes on `ticket/a-07-fixes`

**Windows console host.** When the IDE has no console to share (the CI runner; a GUI IDE,
which also passes `CREATE_NO_WINDOW`), Windows creates a new console for each console child
and starts `conhost.exe` to host it *inside the child's job*. It exits on its own only after
its last client has, so right after the root exited the job still listed it, and `stop` on an
already-exited `cmd /c exit 3` escalated to `Forced` (and `wait` never recorded `Exited`).

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Classify the system console host (`%SystemRoot%\System32\conhost.exe`, by full image path) as an OS helper: not owned, never a leak, never keeps a tree alive, not re-prioritized; it dies with the job (`TerminateJobObject`, `KILL_ON_JOB_CLOSE`)** | No extra waiting; one cached path compare per member | `Exited` means what it says; leak lists show only the user's processes | — | A conhost whose clients are still alive is not reported, but those clients are, so no leak is hidden |
| B. After the root exits, wait (≤ ~250 ms) for the job to empty | Adds latency to every stop and `wait` of a console child | Same results, slower | Cancel feels slower | Timing-dependent tests |
| C. Match by file name `conhost.exe` only | Same as A | Same | — | A user program with that name would be treated as a helper |

Decision: A. In the per-process kill path (epmd in the job) the console host is left running:
epmd may be its client, and it exits by itself once its last client has.

**Windows, epmd and CTRL_BREAK.** While a never-owned process is in the job, `stop` no longer
sends CTRL_BREAK to the root's group: a console event reaches every process of the group, and
an `epmd` sharing that console (any epmd not started `DETACHED_PROCESS` the way `erl.exe`
does) would die of it. Parity with Unix, which signals process by process when epmd shares
the group. Cost: such a tree gets only WM_CLOSE before the forced stop; a BEAM node has no
console-event graceful stop anyway (Consequences above).

**macOS priority read-back.** `getpriority(PRIO_DARWIN_PROCESS, pid)` cannot read another
process: XNU's `get_background_proc` (`bsd/kern/kern_resource.c`, same in xnu-7195 and
xnu-11215 / macOS 15) returns `proc_get_task_policy(current_task(), ...)`, the *caller's* own
state, while `setpriority` changes the target's. Lowering worked; reading it back always said
`Normal`. The state is now read from `proc_pidinfo(PROC_PIDTBSDINFO)`: `pbi_flags` carries
`PROC_FLAG_EXT_DARWINBG` (0x10000, `sys/proc_info_private.h`), filled from the target task
by `proc_get_darwinbgstate`. Only the external flag is read and restored, since that is the
one another process sets; a process that backgrounds itself (internal flag) reports `Normal`.
Rejected: inferring the state from thread priorities (`PROC_PIDTHREADINFO`), which is
indirect and changes with QoS.

**Test expectations corrected, not behaviour.** (1) Windows priority: a child inherits
`BELOW_NORMAL`/`IDLE` from its creator (`CreateProcessW` docs), and the CI test process ran
below normal, so the child started `Low`; the test now uses the inherited class as baseline.
(2) Windows epmd stand-in: std quotes an argument containing `"` as `\"`, which `cmd.exe /c`
does not understand, so `start /b "" "...\epmd.exe"` never started the stand-in; the script
now finds it through `PATH` without quotes.
