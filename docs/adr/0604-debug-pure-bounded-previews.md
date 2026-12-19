# 0604 — Pure, bounded, masked previews; Elixir exception names

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0103, 0294, 0572, 0605

## Context
Mailboxes, callers' requests, the call history and crash reports show terms that can be
huge: a `Plug.Conn`, a 100,000-entry map, a binary of megabytes. The history renders a
preview for every call and return in a traced process, so its cost is the overhead.
`Kernel.inspect/2` runs user `Inspect` implementations, which is user code and unbounded
in time, and it walks whole maps to sort them.

## Decision
- **`iridis_dbg_beam:preview/1,2,3`** is a pure Elixir-style printer with no user code.
  - Budgets: 6 levels, 20 elements per collection, 480 bytes (160 in the history).
  - Structs print as `%Mod{...}`, keywords as `key: value`, binaries as quoted strings.
  - Maps are cut at the first N pairs without walking them: sorted when they have at most
    32 keys, otherwise in iterator order. Large tuples are cut with `element/2`.
  - So a preview's cost is bounded by its budget, not by the term.
- **Masking as in DBG-05.** The agent's secret predicate (`secret` in its options; the
  helper's `is_secret/1` by default) masks secret map keys, struct fields and keyword
  keys as `"*****"`. This is the same predicate DBG-05's variables and value pages use
  (ADRs 0294, 0572). The watcher, the recorder and mailbox workers get it at start
  (`iridis_dbg_secret` in their dictionary).
  - Not done: DBG-05's redaction of secret strings wherever they appear. It needs a
    binding to learn the strings from, and a mailbox message has none.
- **Elixir exception names** (`exception/2`, when `Elixir.Kernel` is loaded).
  - Erlang errors map to the exception Elixir would raise: `{badkey, K}` →
    `KeyError "key K not found"`, `badarg` → `ArgumentError`, `function_clause` →
    `FunctionClauseError`, and so on.
  - Messages are built for KeyError, MatchError, CaseClauseError, BadMapError,
    FunctionClauseError and UndefinedFunctionError when their `message` field is empty,
    without calling `Exception.message/1`.

## Alternatives
- **`inspect/2` with limits.** Rejected: it runs user `Inspect`, and its map sorting is
  O(n log n) on the whole map before `limit` applies. This was the cause of half the
  first history overhead.
- **Sending raw terms to the host.** Rejected: unbounded copies through the channel, and
  the host cannot mask by Elixir rules without the same printer.
- **Redacting secret values as text everywhere.** Deferred: no binding to learn the
  strings from. Key masking covers the cases the tests have.

## Consequences
- Previews look like `inspect` for common terms. Opaque structs show their fields, not
  their custom `Inspect`, which is the safer choice for a debugger.
- The crash in the gated test reads `KeyError: key {:missing, 70} not found` instead of
  `{:badkey, ...}`.
