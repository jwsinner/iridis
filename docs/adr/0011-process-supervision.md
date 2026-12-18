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

### R1 (2026-12-18): first Tier 2 runs, fixes on `ticket/a-07-fixes`

Found by CI run 50199601508 (windows-2025, macos-15) and diagnosed with runs 50202656808 and
50203424049, whose assertion messages print the job's PIDs, names (Toolhelp), parents and
liveness.

**Windows: a job's PID list is not proof of life, in either direction.**
(a) After `wait()` on `cmd /c exit 3` returned, `JobObjectBasicProcessIdList` still listed
one PID whose image could not be queried, so `stop` saw an owned process and reported
`Forced`. It was a process that had already exited (most likely the root, whose handle std's
`Child` keeps open): it vanished once each listed PID was also checked for liveness.
(b) Right after `TerminateJobObject` the list was empty while a killed `ping` still ran, so
`stop` returned and the test found a survivor. Microsoft's `TerminateProcess` docs: "asynchronous;
it initiates termination and returns immediately".

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Listing: open each PID (`QUERY_LIMITED_INFORMATION \| SYNCHRONIZE`), drop it if signaled. Forced stop: open `TERMINATE \| SYNCHRONIZE` handles before killing, then wait on them, bounded by the remaining `kill_wait` (100 ms on drop)** | One extra zero-timeout wait per member per poll; the forced path waits only as long as the kernel takes (ms) | `Exited`/`remaining` are exact; no survivor after `stop` | — | A process forked between listing and killing has no pre-opened handle; the existing re-list loop catches it |
| B. Keep a handle to every member ever seen inside `Tree` and report until signaled | Fewer re-opens | Exact in the graceful path too | — | Needs interior mutability in `members(&self)` (no locks allowed in this hot crate) |
| C. Fixed sleep after killing | Slower, still racy | — | — | Timing-dependent |

Decision: A. Accepted gap: in the graceful path a process that has just left the list may
take a few more milliseconds to be signaled.

**Windows console host (defensive, not observed).** If the IDE has no console to share
(a GUI IDE), each console child gets a new console whose `conhost.exe` may sit in the job and
outlive the child briefly. Such a process (matched by full path
`%SystemRoot%\System32\conhost.exe`, or by file name when only a Toolhelp name is available)
is an OS helper: not owned, never a leak, never keeps a tree from `Exited`, not
re-prioritized; it dies with the job, and a forced stop waits for it. With epmd in the job it
is not killed (epmd may be its client). The CI runs listed no conhost in any job, so this
path is unproven; alternatives were waiting up to ~250 ms after the root exits (latency on
every stop) or matching by name only (a user program named `conhost.exe` would be hidden).

**Windows, epmd and CTRL_BREAK.** While a never-owned process is in the job, `stop` no longer
sends CTRL_BREAK to the root's group: a console event reaches every process of the group, and
an `epmd` sharing that console (any epmd not started `DETACHED_PROCESS` the way `erl.exe`
does) would die of it. Parity with Unix, which signals process by process when epmd shares
the group. Cost: such a tree gets only WM_CLOSE before the forced stop; a BEAM node has no
console-event graceful stop anyway (Consequences above).

**macOS priority read-back.** `getpriority(PRIO_DARWIN_PROCESS, pid)` cannot read another
process: XNU's `get_background_proc` (`bsd/kern/kern_resource.c`, same in xnu-7195 and
xnu-11215 / macOS 15) returns `proc_get_task_policy(current_task(), ...)`, the *caller's*
state, while `setpriority` changes the target's. Lowering worked; reading it back always said
`Normal`. The state is now read from `proc_pidinfo(PROC_PIDTBSDINFO)`: `pbi_flags` carries
`PROC_FLAG_EXT_DARWINBG` (0x10000, `sys/proc_info_private.h`), filled from the target task
by `proc_get_darwinbgstate`. Only the external flag is read and restored, since that is the
one another process sets; a process that backgrounds itself (internal flag) reports `Normal`.
Rejected: inferring the state from thread priorities (`PROC_PIDTHREADINFO`), which is
indirect and moves with QoS.

**Test expectations corrected, not behaviour.** (1) Windows priority: the child of the CI
test process started `BELOW_NORMAL` before anything lowered it. A child inherits
`BELOW_NORMAL`/`IDLE` from its creator (`CreateProcessW` docs, priority flags), and
`restore_priority` correctly returned to that saved class; the test now takes the inherited
class as its baseline and lowers strictly below it. (2) Windows epmd stand-in: std quotes an
argument containing `"` as `\"`, which `cmd.exe /c` does not understand, so
`start /b "" "...\epmd.exe"` never started the stand-in; the script now finds it through
`PATH` without quotes.

### R2 (2026-12-18): Unix trees follow `setsid` descendants and survive no IDE crash

D2 A is extended on Unix by [ADR 0210](0210-unix-owned-trees-include-setsid-descendants.md).
Members are also the descendants, by parent PID, that left the group and session (every
BEAM port program does, through `erl_child_setup`), and those stay owned once re-parented
(tracked by PID and start time, with pidfds on Linux). This replaces the consequence "a
process that daemonizes itself escapes leak checks". A process that has finished
daemonizing (double fork) still does. The consequence "if the IDE crashes, owned trees
survive" is closed by [ADR 0211](0211-unix-crash-cleanup-reaper.md): a reaper process kills
them, and the run-file follow-up is dropped.
