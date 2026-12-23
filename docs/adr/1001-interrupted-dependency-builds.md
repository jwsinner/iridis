# 1001 — An interrupted dependency build is named and repaired: "Rebuild <dep>" deletes the half-written generated sources, then runs `mix deps.compile <dep> --force`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch D, under spec §13.0 · **Tickets:** C-22, O-02, F-03a · **Related:** ADRs 0950–0959 (batch B, which found it), the job queue (`ide_mix::jobs`), the process reaper (`ide-proc`)

## Context
Batch B found this: kill the IDE while the first Run Credo compiles the project's
dependencies, restart, and every Run Credo then fails with "could not compile dependency
:erlex" until the user repairs it by hand.

**Root cause** (reproduced outside the IDE in a copy of `crates/ide-mix/tests/data/lint_demo`,
Elixir 1.20.5, OTP 27):

- erlex ships `src/erlex_parser.yrl` and `src/erlex_lexer.xrl`. Mix's yecc and leex
  compilers write `deps/erlex/src/erlex_parser.erl` and `erlex_lexer.erl` **in place**,
  next to their sources.
- Mix decides whether a generated file is stale by modification time only
  (`Mix.Compilers.Erlang` calls `Mix.Utils.stale?`). After a successful generation it
  sets the output's mtime to a whole second (`File.touch!(output, timestamp)`) and, after
  the whole batch, writes the manifest `_build/<env>/lib/erlex/.mix/compile.yecc`
  (`compile.leex`).
- Stopping the VM mid-write leaves the `.erl` half written (36,317 and 78,439 bytes in
  two runs, against 130,523 complete) and newer than its `.yrl`. Every later build
  thinks it is up to date, skips generating it, and fails compiling it.
- A SIGTERM does not help. The IDE's reaper already sends SIGTERM, waits 1 s, then
  SIGKILL (Windows: a job object). The VM's orderly stop ends the writing process too.
  Reproduced with `setsid mix credo` and SIGTERM to the group when the file appears.
- Mix's suggested repair, `mix deps.compile erlex --force`, **does not repair it**:
  `--force` removes `_build/<env>/lib/erlex` and leaves the half-written source, still
  newer than its `.yrl`, so the rebuild fails the same way (checked).

This applies to any dependency with a `.yrl` or `.xrl`, and to any interrupted
`deps.compile`: the IDE closed or killed, a Ctrl+C in a terminal, a machine that shut
down.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Detect the failure, show why, offer "Rebuild <dep>": a job through the queue that, right before it starts, deletes the dependency's generated `.erl` files (those with a `.yrl`/`.xrl` beside them) and then runs `mix deps.compile <dep> --force`** | nothing runs until asked; a rebuild of one dependency (seconds) | one click, in Problems and as the suspect card's fix; the words say what happened | — | deletes files under `deps/`, which Mix regenerates from sources it ships |
| B. Stop Mix more gently, so it never leaves a partial file | — | — | — | not possible: the write is ended by any VM stop, and a crash or power cut cannot be made gentle |
| C. Repair on its own at the next Run Credo | — | no click | — | writes under `deps/` unasked (G15: nothing changes the project unasked); hides what happened |
| D. Offer Mix's `deps.compile <dep> --force` only | — | the fix fails (above) | — | — |
| E. `mix deps.clean <dep>` and fetch again | needs the network, or the Hex cache | slower | — | never contacts hex.pm offline; more than is needed |

## Decision
A (`crates/ide-mix/src/deps_build.rs`).

- `failed_dependency(text)` reads Mix's "could not compile dependency :X" from any job's
  output.
- `inspect(root, dep)` reports `Interrupted([files])` when a generated source has no
  manifest record in any environment's build and its mtime has a sub-second part (Mix
  sets a whole second only on success). Otherwise `Unknown`. The rebuild repairs both
  cases; the state only changes the words.
- `rebuild_request(root, dep, env)` is a `DepsCompile` job (trust-gated, one writer per
  build root) with a `before_start` hook that deletes the generated sources. The hook
  runs only when the job really starts, after the trust check.
- **Where it is offered:**
  - Problems: Credo's row says "failed: the dependency erlex did not compile" and shows a
    **Rebuild erlex** button. Its tooltip explains why. The Rebuild runs in the RUN dock,
    and Credo runs again when it succeeds (`workspace_lint.rs`, `problems.rs`).
  - The suspect card (O-02), for any task's output with Mix's words:
    `Command::RebuildDependency`, labelled certain (Mix named it), trust-gated like every
    command fix.

## Consequences
- Gated test `an_interrupted_dependency_build_is_named_and_rebuilt` (`ide-mix/tests/lint.rs`):
  the queue's own cancel (what the IDE's stop does) interrupts the first Credo, and the
  test finds `Interrupted(["src/erlex_parser.erl"])`. The next Credo fails with
  `failed_dependency == "erlex"`, the rebuild succeeds, and Credo then finds the
  `IO.inspect` issue.
- Crash case `mid-credo-deps`: kill the IDE when `deps/erlex/src/erlex_parser.erl`
  appears, restart, and Run Credo. Problems must offer Rebuild erlex, and after the click
  Credo finds the issue. The VM sometimes finishes the write before it dies, and Mix
  then stamps the parser with a whole second. In that case the case leaves what a kill
  that lands leaves (the first 36 KB, a sub-second mtime, erlex's build removed), so
  the repair path is always exercised. In a run on 2026-12-23 the kill landed for real:
  107,379 bytes left, Run Credo said "failed: the dependency erlex did not compile", and
  after Rebuild erlex it said "1 issue · 3.0 s".
- Unit tests `mix_names_the_dependency`,
  `a_generated_source_never_recorded_is_an_interrupted_build`,
  `a_dependency_mix_could_not_compile_is_rebuilt` (ide-suspect).
- Not covered: a dependency whose build was cut while it wrote a `.beam`. Mix compiles
  `.ex` files with a manifest written last, so a half-written beam is rebuilt by Mix
  itself. The Rebuild offer still appears for any "could not compile dependency".

## How to overrule
Drop the `before_start` hook to keep Mix's own `--force` (it does not repair the yecc
case), or remove the offer and document the manual repair: delete
`deps/<dep>/src/<name>.erl` for each `.yrl`/`.xrl`, then `mix deps.compile <dep> --force`.
