# 1200 — Iridis's own tool VMs write no `erl_crash.dump`: a killed tool run leaves nothing in the project

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch S, under spec §13.0 · **Tickets:** hardening S (finding 1; the `mid-credo` flake of batch Q) · **Related:** ADRs 0210, 0211, 0955, 1081

## Context
Batch Q saw the crash case `mid-credo` fail once in four runs, at a host load of about 27: a
killed Credo run left `erl_crash.dump` in the project. It guessed at the reaper's kill order
(ADR 0210): `erl_child_setup` killed before the VM, so the VM sees its port program die and
writes a dump.

## Research
Measured on this machine (Linux 6.8, 16 threads; OTP 29.2, Elixir 1.20.5, Credo 1.7.19).

- **The kill order is not it.** The crash reaper (ADR 0211) sends SIGTERM to the primary
  members only (the VM); escaped members (`erl_child_setup`, port programs) get it once the
  primary ones are gone, and `erl_child_setup` ignores it anyway. After the 1 s grace it
  SIGSTOPs every member, rescans, then SIGKILLs: a stopped VM runs no code, so it cannot
  write a dump whatever order the SIGKILLs go in. `OwnedProcess::stop` uses the same order.
- **The real cause: the IDE's death closes the VM's output pipes.** The tool's stdout and
  stderr are pipes the IDE reads. When the IDE dies, they close at once; the reaper's
  SIGTERM comes after, and the VM's graceful shutdown (`init:stop`) takes time. If Credo
  prints its result in that window (it prints the JSON at the end), the write fails
  (`:terminated`), the error report to stderr fails too, and the VM halts "during boot"
  with a dump in its working directory, the project.
  - `mix credo --format json` in a copy of `lint_demo`, both pipes closed after 0.3 s:
    `erl_crash.dump` written, slogan `Runtime terminating during boot ({badarg,[{io,put_chars,[standard_error,…`.
  - The same with SIGTERM at 0.8 s or 1.0 s: no dump; at 1.1, 1.2, 1.25 or 1.3 s (within
    about 0.2 s of Credo's output): a dump each time. Under load the window is wider.
  - `mid-credo` on main, under a load of 51 to 64 (22 CPU-burning loops this batch started,
    plus the other batches): 11 of 20 runs failed with `+erl_crash.dump`, and one passing run
    had a dump in the project after its check. Every dump kept had a "Runtime terminating
    during boot" slogan from a failed write to standard error, or from the `elixir`
    application's start returning that error.
- **`ERL_CRASH_DUMP_SECONDS=0`** makes the runtime write no dump at all and exit at once
  (OTP's `erl` documentation; observed: the same closed-pipe run, no file, exit 1).
  `ERL_CRASH_DUMP=<path>` moves the dump instead.
- **Every place Iridis starts a BEAM**, and what it runs:
  - Iridis's own work, the user does not watch the VM itself: Mix jobs (Credo, Dialyzer,
    compile, `deps.get`, `deps.compile`, format, other tasks run through the job queue), the
    project probe, the doctor's runtime probe, the formatter runner, the ExUnit formatter's
    `elixirc`, the docs reader, generator previews, New Project, macro expansion, Expert
    (and the engine it starts).
  - The user's own program: Run and IEx (`run_config`, the runtime helper loads into that
    VM), test runs (`ide-exunit` runner, and a `Test` job), debug sessions (the user's VM with
    the helper), terminals (the user's shell).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `ERL_CRASH_DUMP_SECONDS=0` on Iridis's tool VMs, unless the user set `ERL_CRASH_DUMP` or `ERL_CRASH_DUMP_SECONDS`; the user's programs keep OTP's default** | A crashing tool VM exits at once instead of writing a dump (a Dialyzer that ran out of memory writes hundreds of MB) | One helper, `child_env::no_crash_dump`, and `Toolchain::tool_command`; the user's own setting wins | No stray file in the project, from a kill or from a tool's own crash | A tool VM's own crash leaves no dump to look at (its output still says why it failed) |
| B. `ERL_CRASH_DUMP=<app data>/crash-dumps/<tool>.dump` | Dumps still written | A dump kept for bug reports | — | Disk use to manage (one file per tool can still be large), a path to pass to every crate |
| C. Change the kill order | — | — | — | Not the cause (above) |
| D. The reaper keeps a copy of each tree's pipe read ends (`SCM_RIGHTS`), so the pipes outlive the IDE until the SIGTERM | One `sendmsg` per spawn | Covers every child, BEAM or not | — | A child whose reader the IDE dropped on purpose would block on a full pipe instead of failing: a change to every spawn in the hardening window |
| E. Delete a new `erl_crash.dump` after a killed run | — | — | — | Cannot tell Iridis's from the user's; a user's dump must never be deleted |
| F. A, plus the same for the user's programs | — | — | — | The user's own crash dumps (a real crash of their app) would be lost |

## Decision
**A.**
- `ide_mix::child_env::no_crash_dump(spec)` sets `ERL_CRASH_DUMP_SECONDS=0` unless `spec` sets
  (non-empty) `ERL_CRASH_DUMP` or `ERL_CRASH_DUMP_SECONDS`, or inherits one from Iridis's
  environment (a cleared environment inherits nothing).
- `Toolchain::tool_command(kind)` is `command(kind)` with it. Used by the project probe, the
  formatter runner, the docs reader, generator previews and macro expansion; New Project,
  the doctor's probe, the ExUnit formatter's compile and Expert's launch call the helper
  directly; the job queue applies it to every job but `Test`.
- Run, IEx, test runs, debug sessions and terminals are unchanged.

## Reasoning
1. **Performance.** Nothing extra per spawn; a crashing tool VM no longer spends time writing
   a dump.
2. **Developer experience.** One rule in one place; a user who wants dumps from tools sets
   `ERL_CRASH_DUMP` (or the seconds) as for any BEAM.
3. **UI polish.** The project never gains a file the user did not make.

## Consequences
- `mid-credo` under the same load: 0 failures in 22 runs (from 11 in 20), and no dump in any
  project after the run.
- If Iridis is killed during a test run, a Run or an IEx session, that VM can still write
  `erl_crash.dump` into the project, as when the terminal running `mix test` closes under
  it. Listed under "Not done" in `docs/progress.md`; option D would cover it.
- ADR 0210's kill order stands; its "no `erl_crash.dump`" holds for stops while the IDE lives.

## Tests
- `ide-mix` `jobs::tests::unix::tool_jobs_write_no_crash_dump_and_test_runs_keep_the_default`
  (failed on main: `Task("credo")`, left `None`, right `Some(Some("0"))`).
- `ide-mix` `child_env::tests::tool_vms_write_no_crash_dump_unless_the_user_chose`.
- Gated `ide-mix/tests/lint.rs::credo_whose_output_closes_leaves_no_crash_dump`: real Credo,
  both pipes dropped at once. The control (the command as main ran it) leaves
  `erl_crash.dump`; `tool_command` leaves none.
- The crash case `mid-credo`, looped under load (numbers above).

## How to overrule
Make `no_crash_dump` return `spec` unchanged; tool VMs then write dumps into the project
again when Iridis dies under them.
