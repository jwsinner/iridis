# 0858 — The helper's clause matcher: pure, bounded, no atoms, nothing loaded

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for O-02, under spec §13.0 · **Tickets:** O-02 · **Related:** ADRs 0797 (helper methods), 0857; `docs/protocol/runtime-helper.md`

## Context
Without blame (a GenServer crash, a request error) the comparison has to be made from
the arguments Logger printed and the function's compiled clauses. The ticket says: the
helper re-runs each clause's pattern and guard purely (guard-safe BIFs only), bounded by
a term-size cap and a timeout, and the clause match runs no app code.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Call the function with the arguments in the app | one call | exact | — | runs app code (side effects); forbidden |
| B. `:erl_eval` the clause patterns and guards | fast | close to exact | — | evaluates arbitrary expressions in guards (local calls, `defguard` expansions are fine, but a mistaken allowlist runs code); creates atoms |
| C. A matcher written in the helper: read the clauses from the loaded module's debug info, parse the printed arguments without creating atoms, match patterns three-valued, evaluate guards calling only `erl_internal` guard BIFs, type tests, arithmetic, comparison and boolean operators | ~2.4 ms per request (measured) | exact for printable values, "unknown" for the rest | — | code to maintain (about 620 lines of Erlang) |

## Decision
C, `helper/src/iridis_helper_clause.erl`:

- **IDs:** method CLAUSE_MATCH **0x0400** (0x0401–0x040F reserved), events 0x0500–0x050F
  reserved and unused, capability **bit 10 (1024)**. The host's channel capabilities
  include the bit (`session.rs`); `RuntimeClient::clause_match` needs a valid
  `TrustedProject` grant (`RuntimeError::Untrusted` otherwise) and the capability.
- **Nothing loaded, nothing run:** the module must already be loaded (found by name in
  `code:all_loaded()`); the `.beam` on disk must have the loaded module's MD5
  (`stale` otherwise); the debug-info backend must be `elixir_erl` or
  `erl_abstract_code` (anything else is not called: `no_debug_info`).
- **No atoms:** arguments are parsed by `Code.string_to_quoted/2` with
  `existing_atoms_only` and a `static_atoms_encoder` that keeps every atom a binary; a
  printed atom becomes an atom only when the clauses name it, else it is compared by
  name. `#Name<…>` values and `...` (Logger's truncation, an open map) are opaque: they
  match a variable and are "unknown" against anything else. The module also never imports
  `binary_to_existing_atom` (`helper_elixir`'s import test).
- **Bounds:** each argument ≤ 16 KiB, ≤ 32 arguments, ≤ 20,000 term nodes; the worker's
  heap is capped at 4,000,000 words (killed beyond), and the request has a 3,000 ms
  deadline after which the dispatcher kills it.
- **Answer:** per clause its line, per argument `true | false | unknown`, the guard
  `true | false | unknown` and whether it has one; or `not_loaded`, `stale`,
  `no_debug_info`, `no_function` (with the arities that exist), `no_elixir`.
- **Trust (G9):** the UI asks only in a trusted folder with the app attached; otherwise the
  card says why ("Trust this folder…", "Run the app…").

## Consequences
- The gated `live_elixir` test `clause_match_in_the_running_app` runs it against the
  phoenix fixture's `ShopWeb.ProductLive.Index.handle_event/3`: `not_loaded` before the
  module is loaded, the failing argument per clause after, a guard that is false, an
  unknown module, a wrong arity with the arities, a revoked grant refused, and 300 fresh
  atom names in arguments adding fewer than 10 atoms (3 observed, from the test's own eval
  round trips). `PERF clause.match` was about 2.4 ms.
