# 0959 — Two flakes from the repeated runs, fixed at their cause: Expert's own `mix.lock` in `mid-edit`, and the Phoenix exercise's late default in `learn-elixir`

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** F-03a, N-01 · **Related:** ADRs 0082, 0311, 0626, 0951, 0958

## Context
Hardening batch B runs every journey and crash case at least three times (ADR 0951). Two
cases failed once each in the first round. Neither was a product bug.

**`mid-edit`: "the project changed under a crash with unsaved text: [\"+mix.lock\"]".**
- The case opens the `library` fixture, types unsaved text, waits 2.5 s, kills the IDE,
  and then checks that the project is byte-identical.
- The fixture declares dev dependencies (credo, dialyxir, ex_doc) but ships no `mix.lock`.
- Expert fetches missing dependencies by itself (`autoFetchDependencies`, ADR 0082). It
  wrote `mix.lock` and `deps/` 3.2–3.4 s after the open (logged as "re-probe trigger:
  MixLock").
- Under load above ~30, Expert was slower than the kill, so the case passed in F-03a and
  in two of three runs here. At load ~12 it fails every time (reproduced alone).
- The Iridis log shows no Iridis Mix job, so this is Expert's documented behaviour.

**`learn-elixir`: "every exercise fails".**
- Run All Tests said "Did not start": `Unchecked dependencies for environment test:
  phoenix`.
- The Phoenix route exercise had been created, although the journey unticks it.
- The checkbox's default (`learn_options`) is on only when the toolchain check has found
  Hex and Rebar3. The journey read the box before that check ended, saw it unticked, and
  left it alone. The default then turned on, and Create, which waits for the same check,
  created the project with Phoenix.
- Phoenix's offline `deps.get` then fails: with no lock, Hex picks `plug 1.21.0`, which
  is not in the local Hex cache. That is also why the journey keeps to the plain
  exercises.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Remove each cause: `mid-edit` fetches the fixture's dependencies offline before the snapshot; `learn-elixir` waits for Create to be enabled (the toolchain check done) before reading the box, and waits for it to read unticked after the click** | +1–2 s for the offline fetch | each case waits on state, not on time | — | none |
| B. Leave `mix.lock` out of `mid-edit`'s byte comparison | — | it would hide a real write by Iridis to the lock | — | weaker check |
| C. Send Expert `autoFetchDependencies: false` in the journeys | — | the journeys would no longer test the Expert users get | — | diverges from the product |
| D. Retry | — | — | — | forbidden by the hardening rules; it hides the cause |

## Decision
A (`xtask/src/journeys/crash.rs`, `alpha.rs`, and `App::wait_enabled` in `app.rs`).

## Consequences
- Both cases pass on every run after the fix (counts in `docs/testing/journeys-and-soak.md`).
- Product note, not a bug: on a trusted project whose dependencies are not fetched, Expert writes
  `mix.lock` and `deps/` by itself a few seconds after the open. ADR 0082 asks C-01's
  trust prompt to mention it.

## How to overrule
Revert the two waits. The flakes return, depending on load.
