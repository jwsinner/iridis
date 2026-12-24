# 1241 — Only Iridis's tooling jobs write no crash dump; a Mix task the user picks keeps OTP's default

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch W, under spec §13.0 · **Tickets:** hardening W (finding 2; review of batch S) · **Amends:** ADR 1200

## Context
ADR 1200 set `ERL_CRASH_DUMP_SECONDS=0` on Iridis's own tool VMs, so a VM whose output pipes
close when Iridis dies writes no `erl_crash.dump` into the project, and kept OTP's default
for "the user's own programs". The job queue applied it to every job kind but `Test`, so
the tasks the user picks or types also lost their dump: Run Mix Task… (any task, including
`test` typed as a task), Run Migrations (`ecto.migrate`), Rollback, the generators
(`phx.gen.*`), `run` from a run configuration, the user's own `mix my_app.import`.

## Where the line is
Every Mix task loads `mix.exs` and most compile the project, so "runs the user's code" does
not separate them (ADR 1200 already counts `compile` as tooling). The line that matters for
a crash dump is whose program the VM is:
- **Iridis's tooling:** the build and its upkeep (`compile`, `format`, `deps`, `deps.get`,
  `deps.compile`, `deps.update`, `deps.unlock`, `deps.clean`, `deps.tree`, `hex.*`, `local.*`),
  the linters (`credo`, `dialyzer`), and the tasks whose output Iridis reads for its own views
  (`phx.routes`, `ecto.migrations`). Iridis starts and stops them; the user never watches the
  VM. A dump from these is noise in the project (the reviewer's `deps.clean` counts here: it
  is Mix's code deleting folders).
- **The user's program:** everything else: `test`, `run`, `ecto.migrate`, `ecto.rollback`,
  `ecto.reset`, the generators, `phx.server`, and any task Iridis does not know (a project's
  or a library's own). These are what the user runs in a terminal, where a crash leaves a
  dump to read.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A fixed list of tooling tasks (`JobKind::is_tooling`); every other task keeps the default** | — | One function; a new task defaults to the user's side (a dump kept, never lost) | — | A tooling task not listed may leave a dump if Iridis dies under it (visible, harmless) |
| B. By origin (`Origin::User` keeps the default) | — | — | — | A user's Build or Credo click would write dumps again, which ADR 1200 removed |
| C. A list of the user's tasks, default off | — | — | — | An unknown task (the user's own) would lose its dump: the case ADR 1200 meant to keep |

## Decision
**A.** `JobKind::is_tooling()`: the fixed kinds `Compile`, `DepsGet`, `DepsCompile`, `Format`, and
`Task(t)` for `t` in `TOOLING_TASKS` or with a prefix in `TOOLING_PREFIXES` (`hex.`, `local.`).
`JobQueue::prepare` applies `child_env::no_crash_dump` only when it holds. The user's own
`ERL_CRASH_DUMP` or `ERL_CRASH_DUMP_SECONDS` still wins on either side.

## Tests
`ide-mix` `jobs::tests::unix::user_chosen_mix_tasks_keep_the_crash_dump_and_tooling_writes_none`
(every job kind and the tasks Iridis runs). On main it failed at `Task("test")`: left
`Some(Some("0"))`, right `None` (and the same for `ecto.migrate`, the generators and the rest).
ADR 1200's `tool_jobs_write_no_crash_dump_and_test_runs_keep_the_default` still passes.

## How to overrule
Make `is_tooling` return `!matches!(self, JobKind::Test)`: ADR 1200's rule again.
